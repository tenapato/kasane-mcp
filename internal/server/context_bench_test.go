package server

import (
	"context"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"testing"
	"time"
	"unicode/utf8"

	"github.com/modelcontextprotocol/go-sdk/mcp"
	"github.com/tenapato/kasane-mcp/internal/core"
	"github.com/tenapato/kasane-mcp/internal/search"
)

// Controlled loopback comparison. No production credentials or user workspaces.
// Requires an isolated Qdrant instance. Timing never gates CI.
func TestSyntheticContext(t *testing.T) {
	bin := os.Getenv("KASANE_TEST_LOCAL_BIN")
	url := os.Getenv("KASANE_TEST_QDRANT_URL")
	if os.Getenv("KASANE_COMPARE") != "1" || bin == "" || url == "" {
		t.Skip("opt-in loopback comparison")
	}
	s := testStore(t)
	ctx := context.Background()
	check := func(e error) {
		t.Helper()
		if e != nil {
			t.Fatal(e)
		}
	}
	check(Bootstrap(ctx, s, "bench", "benchmark-local-only"))
	w, e := s.CreateWorkspaceOwned(ctx, "Synthetic", "bench")
	check(e)
	key := core.UUID()
	_, e = s.DB.Exec(ctx, "INSERT INTO agent_keys(id,workspace_id,name,prefix,token_hash,scope) VALUES(gen_random_uuid(),$1,'benchmark','kas_', $2,'read')", w.ID, hashToken(key))
	check(e)
	idx := search.NewQdrant(url, "")
	_, e = idx.Ensure(ctx)
	check(e)
	size := 100
	if raw := os.Getenv("KASANE_RECORDS"); raw != "" {
		size, e = strconv.Atoi(raw)
		check(e)
		if size < 100 || size > 100000 {
			t.Fatal("expected 100..100000 records")
		}
	}
	for i := 0; i <= size; i++ {
		in := core.RememberInput{Title: fmt.Sprintf("service%d", i), Content: fmt.Sprintf("marker%03d release instructions", i)}
		if i == size {
			in = core.RememberInput{Title: "Convention", Kind: "practice", Content: "Verify routing"}
		}
		m, e := s.Remember(ctx, w.ID, in)
		check(e)
		t.Cleanup(func() { m.Deleted = true; _ = idx.Apply(ctx, m) })
		ok, e := s.ProcessOne(ctx, idx.Apply)
		check(e)
		if !ok {
			t.Fatal("missing indexing job")
		}
	}
	srv := httptest.NewUnstartedServer(nil)
	origin := "http://" + srv.Listener.Addr().String()
	a, e := New(s, idx, Config{PublicURL: origin})
	check(e)
	a.indexHealth.recover()
	srv.Config.Handler = a.Handler()
	srv.Start()
	defer srv.Close()
	dir, e := os.MkdirTemp("/tmp", "ks-")
	check(e)
	defer os.RemoveAll(dir)
	check(os.Mkdir(filepath.Join(dir, ".git"), 0700))
	home := filepath.Join(filepath.Dir(dir), filepath.Base(dir)+"-data")
	defer os.RemoveAll(home)
	cmd := func(args ...string) *exec.Cmd {
		c := exec.Command(bin, args...)
		c.Dir = dir
		c.Env = []string{"KASANE_LOCAL_HOME=" + home, "KASANE_MCP_TOKEN=" + key}
		return c
	}
	init, e := cmd("init").Output()
	check(e)
	var local struct {
		ID string `json:"workspace_id"`
	}
	check(json.Unmarshal(init, &local))
	if out, e := cmd("sync", "--origin", origin, "--workspace", w.ID).CombinedOutput(); e != nil {
		t.Fatalf("%s %v", out, e)
	}
	daemon := cmd("daemon")
	check(daemon.Start())
	defer func() { daemon.Process.Kill(); daemon.Wait() }()
	socket := filepath.Join(home, local.ID+".sock")
	for i := 0; i < 100; i++ {
		if _, e = os.Stat(socket); e == nil {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	session, e := mcp.NewClient(&mcp.Implementation{Name: "comparison", Version: "1"}, nil).Connect(ctx, &mcp.StreamableClientTransport{Endpoint: origin + "/mcp", DisableStandaloneSSE: true, HTTPClient: &http.Client{Transport: localAuth{key}}}, nil)
	check(e)
	defer session.Close()
	call := func(name string, args map[string]any, out any) error {
		c, cancel := context.WithTimeout(ctx, 5*time.Second)
		defer cancel()
		v, e := session.CallTool(c, &mcp.CallToolParams{Name: name, Arguments: args})
		if e != nil {
			return e
		}
		if v.IsError {
			return fmt.Errorf("%s failed: %v", name, v.Content)
		}
		raw, e := json.Marshal(v.StructuredContent)
		if e != nil {
			return e
		}
		return json.Unmarshal(raw, out)
	}
	legacy := func(parallel bool, term string) string {
		var profile core.ContextResult
		var hits core.SearchResult
		done := make(chan error, 1)
		readProfile := func() { done <- call("kasane_profile", map[string]any{"workspace_id": w.ID}, &profile) }
		if parallel {
			go readProfile()
		} else {
			var list workspacesResult
			check(call("kasane_workspaces", map[string]any{}, &list))
			if len(list.Workspaces) != 1 || list.Workspaces[0].ID != w.ID {
				t.Fatal("incorrect workspace")
			}
			readProfile()
			check(<-done)
		}
		err := call("kasane_search", map[string]any{"workspace_id": w.ID, "query": term}, &hits)
		if parallel {
			check(<-done)
		}
		check(err)
		if hits.Degraded || profile.Degraded || len(hits.Memories) != 1 || hits.Memories[0].Title != term {
			t.Fatalf("invalid hits on %s", term)
		}
		return core.PackContext(hits.Memories, 12000-profile.Characters).Text + profile.Text
	}
	for _, mode := range []string{"rotating", "repeat"} {
		samples := map[string][]time.Duration{}
		for i := 0; i < 220; i++ {
			q := (i * 7919) % size
			if mode == "repeat" {
				q = 0
			}
			term := fmt.Sprintf("service%d", q)
			paths := []string{"serial", "parallel", "combined", "socket"}
			var expected string
			for j := range paths {
				path := paths[(j+i)%len(paths)]
				start := time.Now()
				var text string
				switch path {
				case "serial", "parallel":
					text = legacy(path == "parallel", term)
				case "combined":
					var reply taskResult
					check(call("kasane_start", map[string]any{"workspace_id": w.ID, "task": term}, &reply))
					text = reply.Text
				case "socket":
					conn, e := net.DialTimeout("unix", socket, time.Second)
					check(e)
					check(conn.SetDeadline(time.Now().Add(time.Second)))
					check(json.NewEncoder(conn).Encode(map[string]any{"version": 1, "task": term, "budget": 12000}))
					var reply core.ContextResult
					check(json.NewDecoder(conn).Decode(&reply))
					conn.Close()
					text = reply.Text
				}
				elapsed := time.Since(start)
				if !strings.Contains(text, "Verify routing") || !strings.Contains(text, fmt.Sprintf("marker%03d", q)) {
					t.Fatalf("%s missed %s", path, term)
				}
				// Only IDs differ across replicas. Compare every other character.
				lines := strings.Split(text, "\n")
				for k, line := range lines {
					if len(line) > 38 && line[0] == '[' && line[37] == ']' {
						lines[k] = line[38:]
					}
				}
				normalized := strings.Join(lines, "\n")
				if expected == "" {
					expected = normalized
				}
				if normalized != expected || utf8.RuneCountInString(text) > 12000 {
					t.Fatalf("unequal context for %s %s", path, term)
				}
				if i >= 20 {
					samples[path] = append(samples[path], elapsed)
				}
			}
		}
		for name, series := range samples {
			if os.Getenv("KASANE_RAW") == "1" {
				raw, _ := json.Marshal(series)
				t.Logf("records=%d mode=%s path=%s ns=%s", size, mode, name, raw)
			}
			sort.Slice(series, func(i, j int) bool { return series[i] < series[j] })
			t.Logf("%s %s p50=%v p95=%v p99=%v", mode, name, series[99], series[189], series[197])
		}
	}
}

type localAuth struct{ key string }

func (t localAuth) RoundTrip(req *http.Request) (*http.Response, error) {
	r := req.Clone(req.Context())
	r.Header.Set("Authorization", "Bearer "+t.key)
	return http.DefaultTransport.RoundTrip(r)
}
