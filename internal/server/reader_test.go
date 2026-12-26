package server

import (
	"context"
	"fmt"
	"net/url"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/tenapato/kasane-mcp/internal/core"
)

func TestReaderConfig(t *testing.T) {
	if r, e := newReader(ReaderConfig{}); r != nil || e != nil {
		t.Fatal("default must be off")
	}
	for _, cfg := range []ReaderConfig{
		{Mode: "all"}, {Mode: "shadow", Binary: "/bin/example", DSNFile: "/tmp/example"},
		{Mode: "canary", Binary: "reader", DSNFile: "/tmp/example", Workspaces: core.UUID()},
		{Mode: "canary", Binary: "/bin/reader", DSNFile: "/tmp/example", Workspaces: "*"},
	} {
		if _, e := newReader(cfg); e == nil {
			t.Fatal("unsafe config", cfg)
		}
	}
}

func TestReaderProtocolFailures(t *testing.T) {
	for name, script := range map[string]string{
		"timeout":         "exec /bin/sleep 10",
		"inherited pipe":  "/bin/sleep 3 & wait",
		"exit":            "exit 1",
		"oversized":       "printf '%600000s\\n' x",
		"wrong id":        `echo '{"version":1,"id":0,"workspace":"test","result":{}}'`,
		"wrong workspace": `echo '{"version":1,"id":1,"workspace":"other","result":{}}'`,
		"malformed":       "echo bad",
	} {
		t.Run(name, func(t *testing.T) {
			exe := filepath.Join(t.TempDir(), "fake")
			if e := os.WriteFile(exe, []byte("#!/bin/sh\nread -r request\n"+script+"\n"), 0700); e != nil {
				t.Fatal(e)
			}
			r := &reader{cfg: ReaderConfig{Binary: exe}}
			defer r.stop()
			start := time.Now()
			_, e := r.exchange(context.Background(), "test", "q", "snapshot", 100)
			if e == nil || r.proc != nil || time.Since(start) > 2*time.Second {
				t.Fatal("worker was not stopped", e)
			}
		})
	}
}

// Run only on an isolated test cluster. The service account owns its schema,
// while the Rust login can see only the scoped view, never the base table.
func TestHostedReader(t *testing.T) {
	bin := os.Getenv("KASANE_TEST_READER_BIN")
	if bin == "" {
		t.Skip("set KASANE_TEST_READER_BIN")
	}
	s := testStore(t)
	ctx := context.Background()
	check := func(e error) {
		t.Helper()
		if e != nil {
			t.Fatal(e)
		}
	}
	w, e := s.CreateWorkspace(ctx, "Enabled")
	check(e)
	other, e := s.CreateWorkspace(ctx, "Excluded")
	check(e)
	var schema string
	check(s.DB.QueryRow(ctx, "SELECT current_schema()").Scan(&schema))
	role := "reader_" + strings.ReplaceAll(core.UUID(), "-", "")
	pass := core.UUID()
	_, e = s.DB.Exec(ctx, fmt.Sprintf("CREATE ROLE %s LOGIN PASSWORD '%s'", role, pass))
	check(e)
	t.Cleanup(func() {
		_, e := s.DB.Exec(ctx, "DROP OWNED BY "+role+"; DROP ROLE "+role)
		if e != nil {
			t.Error(e)
		}
	})
	_, e = s.DB.Exec(ctx, fmt.Sprintf(`
        CREATE VIEW kasane_reader_rows WITH (security_barrier=true) AS
        SELECT workspace_id,kind,id,title,content,source,revision,updated_at,deleted,search_vector FROM memories
        WHERE workspace_id='%s' AND NOT deleted;
        GRANT USAGE ON SCHEMA %s TO %s;
        GRANT SELECT ON kasane_reader_rows TO %s`, w.ID, schema, role, role))
	check(e)
	u, e := url.Parse(os.Getenv("KASANE_TEST_DATABASE_URL"))
	check(e)
	u.User = url.UserPassword(role, pass)
	q := u.Query()
	q.Set("options", "-csearch_path="+schema)
	u.RawQuery = q.Encode()
	file := filepath.Join(t.TempDir(), "dsn")
	check(os.WriteFile(file, []byte(u.String()), 0600))
	r, e := newReader(ReaderConfig{Mode: "shadow", Binary: bin, DSNFile: file, Workspaces: w.ID})
	check(e)
	a := &App{reader: r, store: s}
	t.Cleanup(a.Close)
	key := context.WithValue(ctx, identityKey{}, identity{Workspace: w.ID, Scope: "read"})
	start := func(task string) taskResult {
		result, err := a.start(key, startInput{Task: task})
		check(err)
		return result
	}
	_, e = s.Remember(ctx, other.ID, core.RememberInput{Title: "Deploy", Content: "forbidden"})
	check(e)
	if _, e = a.start(key, startInput{Workspace: other.ID, Task: "deploy"}); e == nil || r.proc != nil {
		t.Fatal("foreign request reached worker")
	}
	_, e = a.simpleTask(ctx, other.ID, "deploy", 12000, false)
	check(e)
	if r.proc != nil || r.stats(other.ID) != nil {
		t.Fatal("cohort bypass")
	}
	m, e := s.Remember(ctx, w.ID, core.RememberInput{Title: "Deploy", Content: "東京 é🙂", Source: "déploy"})
	check(e)
	_, e = s.Remember(ctx, w.ID, core.RememberInput{Title: "Rule", Kind: "practice", Content: "Always verify"})
	check(e)
	first := start("deploy")
	counts := r.scopes[w.ID]
	if counts.matched.Load() != 1 || counts.served.Load() != 0 || strings.Contains(first.Text, "forbidden") || !strings.Contains(first.Text, "東京") {
		t.Fatal("shadow", r.stats(w.ID))
	}
	report, e := s.Quality(ctx, w.ID)
	check(e)
	if report.Calls != 1 {
		t.Fatal("double accounting", report.Calls)
	}
	r.cfg.Mode = "canary"
	if !reflect.DeepEqual(start("deploy"), first) || counts.served.Load() != 1 {
		t.Fatal("verified canary", r.stats(w.ID))
	}
	r.mu.Lock()
	busy := start("deploy")
	r.mu.Unlock()
	if !reflect.DeepEqual(busy, first) || counts.busy.Load() != 1 {
		t.Fatal("busy fallback")
	}
	// Change the record after Go reads, before Rust imports the snapshot.
	_, _, e = s.CompareTask(ctx, w.ID, "deploy", func(snapshot string, notes, profile []core.Memory) {
		_, err := s.Remember(ctx, w.ID, core.RememberInput{ID: m.ID, ExpectedRevision: 1, Title: "Deploy", Content: "edited"})
		check(err)
		got, err := r.exchange(ctx, w.ID, "deploy", snapshot, 12000)
		check(err)
		if got.Text != first.Text {
			t.Fatal("snapshot drift")
		}
	})
	check(e)
	if !strings.Contains(start("deploy").Text, "edited") {
		t.Fatal("edit missing")
	}
	_, e = s.Move(ctx, w.ID, other.ID, m.ID, 2)
	check(e)
	if got := start("deploy"); strings.Contains(got.Text, "edited") || len(got.Matches) > 0 {
		t.Fatal("moved content returned")
	}
	var oldest, newest string
	for i := 0; i < 51; i++ {
		item, err := s.Remember(ctx, w.ID, core.RememberInput{Title: fmt.Sprintf("Tie %03d", i), Content: "marker"})
		check(err)
		if i == 0 {
			oldest = item.ID
		}
		newest = item.ID
	}
	// Every score ties. The original Go query presents the candidates
	// by title even though it selects the newest 51 before sorting.
	baseline, e := (&App{store: s}).simpleTask(ctx, w.ID, "marker", 12000, false)
	check(e)
	full := start("marker")
	if !full.Truncated || len(full.Matches) != 50 || full.Matches[0] != oldest || strings.Contains(full.Text, newest) || !reflect.DeepEqual(baseline, full) || counts.matched.Load() != 5 {
		t.Fatal("rank or clipping", r.stats(w.ID))
	}
	// Simulate a bad view after startup. A mismatch cannot replace Go output.
	_, e = s.DB.Exec(ctx, "CREATE OR REPLACE VIEW kasane_reader_rows AS SELECT workspace_id,kind,id,title,content,source,revision,updated_at,deleted,search_vector FROM memories WHERE false")
	check(e)
	if got := start("marker"); !reflect.DeepEqual(got, full) || counts.mismatch.Load() != 1 {
		t.Fatal("mismatch fallback", r.stats(w.ID))
	}
	if got := start("marker"); !reflect.DeepEqual(got, full) || counts.failed.Load() != 1 || r.proc != nil {
		t.Fatal("cooldown fallback", r.stats(w.ID))
	}
	r.retry = time.Time{}
	r.cfg.Binary = filepath.Join(t.TempDir(), "missing")
	if got := start("marker"); !reflect.DeepEqual(got, full) || counts.failed.Load() != 2 {
		t.Fatal("missing fallback", r.stats(w.ID))
	}
	a.Close()
	if r.proc != nil {
		t.Fatal("worker still running")
	}
}
