package server

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/tenapato/kasane-mcp/internal/core"
)

// ReaderConfig is operator-controlled. No client parameter selects an engine,
// process path, credential or cohort.
type ReaderConfig struct {
	Mode, Binary, DSNFile, Workspaces string
}

type readCounters struct{ matched, mismatch, failed, busy, served atomic.Uint64 }
type reader struct {
	cfg    ReaderConfig
	scopes map[string]*readCounters
	// One request in flight. Other requests immediately take the Go path.
	mu     sync.Mutex
	proc   *exec.Cmd
	stdin  io.WriteCloser
	stdout *bufio.Reader
	pipe   io.ReadCloser
	next   uint64
	retry  time.Time
	closed bool
}

func newReader(cfg ReaderConfig) (*reader, error) {
	if cfg.Mode == "" || cfg.Mode == "off" {
		return nil, nil
	}
	if cfg.Mode != "shadow" && cfg.Mode != "canary" {
		return nil, errors.New("RUST_READER_MODE must be off, shadow or canary")
	}
	if !filepath.IsAbs(cfg.Binary) || !filepath.IsAbs(cfg.DSNFile) {
		return nil, errors.New("Rust reader requires absolute binary and DSN file paths")
	}
	r := &reader{cfg: cfg, scopes: make(map[string]*readCounters)}
	for _, id := range strings.Split(cfg.Workspaces, ",") {
		id = strings.ToLower(strings.TrimSpace(id))
		if !core.ValidID(id) {
			return nil, errors.New("RUST_READER_WORKSPACES requires explicit workspace UUIDs")
		}
		r.scopes[id] = &readCounters{}
	}
	return r, nil
}

func (r *reader) stats(ws string) map[string]any {
	if r == nil {
		return nil
	}
	c := r.scopes[ws]
	if c == nil {
		return nil
	}
	return map[string]any{"mode": r.cfg.Mode, "matched": c.matched.Load(), "mismatched": c.mismatch.Load(),
		"failed": c.failed.Load(), "busy": c.busy.Load(), "served": c.served.Load()}
}

func (r *reader) start() error {
	cmd := exec.Command(r.cfg.Binary)
	cmd.Env = []string{"READER_DSN_FILE=" + r.cfg.DSNFile}
	cmd.Dir = "/"
	in, e := cmd.StdinPipe()
	if e != nil {
		return e
	}
	out, e := cmd.StdoutPipe()
	if e != nil {
		in.Close()
		return e
	}
	if e = cmd.Start(); e != nil {
		in.Close()
		out.Close()
		return e
	}
	r.proc = cmd
	r.stdin = in
	r.pipe = out
	r.stdout = bufio.NewReaderSize(out, 512<<10)
	return nil
}

func (r *reader) stop() {
	if r.proc != nil {
		_ = r.stdin.Close()
		_ = r.proc.Process.Kill()
		_ = r.proc.Wait()
		r.proc = nil
		r.stdout = nil
		r.pipe = nil
		r.stdin = nil
	}
}

func (a *App) Close() {
	if r := a.reader; r != nil {
		r.mu.Lock()
		defer r.mu.Unlock()
		r.closed = true
		r.stop()
	}
}

type packedRead struct {
	core.ContextResult
	Matches []string `json:"matched_ids"`
}

// exchange is called with mu held. Kill on framing errors and deadlines.
// Reusing that stream could associate a late reply with a different caller.
func (r *reader) exchange(ctx context.Context, ws, task, snapshot string, budget int) (out packedRead, err error) {
	if r.closed || time.Now().Before(r.retry) {
		return out, errors.New("reader unavailable")
	}
	ctx, cancel := context.WithTimeout(ctx, 300*time.Millisecond)
	defer cancel()
	defer func() {
		if err != nil {
			r.stop()
			r.retry = time.Now().Add(time.Second)
		}
	}()
	if r.proc == nil {
		if err = r.start(); err != nil {
			return out, err
		}
	}
	process := r.proc.Process
	stopped := make(chan struct{})
	// A wrapper may have passed the pipes to a child. Killing only the
	// immediate process would leave ReadSlice waiting for that child.
	stop := context.AfterFunc(ctx, func() {
		_ = process.Kill()
		_ = r.pipe.Close()
		_ = r.stdin.Close()
		close(stopped)
	})
	defer func() {
		if !stop() {
			<-stopped
			err = ctx.Err()
		}
	}()
	r.next++
	req := map[string]any{"version": 1, "id": r.next, "workspace": ws, "snapshot": snapshot, "task": task, "budget": budget}
	if err = json.NewEncoder(r.stdin).Encode(req); err != nil {
		return out, err
	}
	line, e := r.stdout.ReadSlice('\n')
	if e != nil {
		return out, e
	}
	var resp struct {
		Version   int
		ID        uint64
		Workspace string
		Result    *packedRead
	}
	if err = json.Unmarshal(line, &resp); err != nil {
		return out, err
	}
	if resp.Version != 1 || resp.ID != r.next || resp.Workspace != ws || resp.Result == nil {
		return out, fmt.Errorf("unexpected reader response")
	}
	return *resp.Result, ctx.Err()
}

// The Go result is the reference in both rollout modes. Never release a
// single byte from an unmatched result. Authorization and accounting remain
// outside the worker and run once per client request.
func (a *App) simpleTask(ctx context.Context, ws, task string, n int, observe bool) (taskResult, error) {
	var out taskResult
	out.Selection = "postgres"
	var notes, profile []core.Memory
	var e error
	compared := false
	if r := a.reader; r != nil {
		if c := r.scopes[ws]; c != nil {
			if !r.mu.TryLock() {
				c.busy.Add(1)
			} else if r.closed || time.Now().Before(r.retry) {
				r.mu.Unlock()
				c.failed.Add(1)
			} else {
				notes, profile, e = a.store.CompareTask(ctx, ws, task, func(snapshot string, ns, ps []core.Memory) {
					out.ContextResult, out.Matches = packTask(ns, ps, 0, n)
					compared = true
					got, err := r.exchange(ctx, ws, task, snapshot, n)
					switch {
					case err != nil:
						c.failed.Add(1)
					case !reflect.DeepEqual(got, packedRead{out.ContextResult, out.Matches}):
						c.mismatch.Add(1)
						r.stop()
						r.retry = time.Now().Add(time.Second)
					default:
						c.matched.Add(1)
						if r.cfg.Mode == "canary" {
							out.ContextResult, out.Matches = got.ContextResult, got.Matches
							c.served.Add(1)
						}
					}
				})
				r.mu.Unlock()
				if e != nil {
					c.failed.Add(1)
				}
			}
		}
	}
	if !compared {
		notes, profile, e = a.store.Task(ctx, ws, task)
		if e != nil {
			return out, e
		}
		out.ContextResult, out.Matches = packTask(notes, profile, 0, n)
	}
	if observe {
		a.recordContextUsage(ctx, ws, append(notes[:min(50, len(notes))], profile...), out.ContextResult)
		a.store.Observe(ctx, ws, out.MemoryIDs, task != "" && len(notes) == 0)
	}
	return out, nil
}
