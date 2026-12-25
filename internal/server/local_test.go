package server

import (
	"bytes"
	"context"
	"encoding/json"
	"github.com/tenapato/kasane-mcp/internal/core"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
)

// Opt into this cross-language test with a built local release binary.
func TestLocalDevices(t *testing.T) {
	binary := os.Getenv("KASANE_TEST_LOCAL_BIN")
	if binary == "" {
		t.Skip("set KASANE_TEST_LOCAL_BIN")
	}
	s := testStore(t)
	ctx := context.Background()
	if err := Bootstrap(ctx, s, "owner", "test-password-long"); err != nil {
		t.Fatal(err)
	}
	ws, e := s.CreateWorkspaceOwned(ctx, "Demo", "owner")
	if e != nil {
		t.Fatal(e)
	}
	key := core.UUID()
	_, e = s.DB.Exec(ctx, "INSERT INTO agent_keys(id,workspace_id,name,prefix,token_hash,scope) VALUES(gen_random_uuid(),$1,'local','kas_', $2,'write')", ws.ID, hashToken(key))
	if e != nil {
		t.Fatal(e)
	}
	srv := httptest.NewUnstartedServer(nil)
	origin := "http://" + srv.Listener.Addr().String()
	a, e := New(s, nil, Config{PublicURL: origin})
	if e != nil {
		t.Fatal(e)
	}
	handler := a.Handler()
	var drop, neverDelivered atomic.Bool
	srv.Config.Handler = http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if neverDelivered.Load() {
			raw, err := io.ReadAll(r.Body)
			if err != nil {
				http.Error(w, "read", 500)
				return
			}
			r.Body = io.NopCloser(bytes.NewReader(raw))
			if bytes.Contains(raw, []byte(`"push":`)) && neverDelivered.Swap(false) {
				http.Error(w, "not received", 503)
				return
			}
		}
		if drop.Load() && r.Method == "POST" {
			recorder := httptest.NewRecorder()
			handler.ServeHTTP(recorder, r)
			if strings.Contains(recorder.Body.String(), `"revision":1`) && !strings.Contains(recorder.Body.String(), `"events"`) && drop.Swap(false) {
				http.Error(w, "simulated response lost", 503)
				return
			}
			w.WriteHeader(recorder.Code)
			w.Write(recorder.Body.Bytes())
			return
		}
		handler.ServeHTTP(w, r)
	})
	srv.Start()
	defer srv.Close()
	repo := t.TempDir()
	if e = os.Mkdir(filepath.Join(repo, ".git"), 0700); e != nil {
		t.Fatal(e)
	}
	homes := []string{filepath.Join(t.TempDir(), "private"), filepath.Join(t.TempDir(), "private")}
	run := func(device int, fail string, args ...string) map[string]any {
		t.Helper()
		cmd := exec.Command(binary, args...)
		cmd.Dir = repo
		cmd.Env = []string{"KASANE_LOCAL_HOME=" + homes[device], "KASANE_MCP_TOKEN=" + key}
		output, err := cmd.CombinedOutput()
		if fail != "" {
			if err == nil || !strings.Contains(string(output), fail) {
				t.Fatalf("%v expected %s got %s %v", args, fail, output, err)
			}
			return nil
		}
		var v map[string]any
		if err != nil || json.Unmarshal(output, &v) != nil {
			t.Fatalf("%v: %s %v", args, output, err)
		}
		return v
	}
	for i := range homes {
		run(i, "", "init")
		run(i, "", "sync", "--origin", origin, "--workspace", ws.ID)
	}
	id := run(0, "", "remember", "--title", "Plan", "before")["id"].(string)
	drop.Store(true)
	run(0, "503", "sync")
	if run(0, "", "sync", "--pull-only")["sync"].(map[string]any)["awaiting_receipt"] != false {
		t.Fatal("lost ack not recovered")
	}
	run(0, "", "remember", "--id", id, "--expected-revision", "1", "--title", "Plan", "edited")
	run(0, "", "sync")
	run(1, "", "sync")
	copy := run(1, "", "export")
	if copy["content"] != "edited" {
		t.Fatal(copy)
	}
	other := copy["id"].(string)
	run(1, "", "remember", "--id", other, "--expected-revision", "1", "--title", "Plan", "conflicting")
	run(0, "", "remember", "--id", id, "--expected-revision", "2", "--title", "Plan", "winning")
	run(0, "", "sync")
	run(1, "conflict", "sync")
	if run(1, "", "export")["content"] != "conflicting" {
		t.Fatal("offline edit lost")
	}
	run(1, "", "sync", "--take-remote", other, "--expected-revision", "2")
	if run(1, "", "export")["content"] != "winning" {
		t.Fatal("resolution failed")
	}
	run(0, "", "forget", id, "--expected-revision", "3")
	run(0, "", "sync")
	run(1, "", "sync")
	if run(1, "", "status")["memory_count"] != float64(0) {
		t.Fatal("tombstone lost")
	}
	serverID := run(1, "", "remember", "--title", "After", "retained")["id"].(string)
	run(1, "", "sync")
	run(0, "", "sync")
	replica := run(0, "", "export")
	localID := replica["id"].(string)
	if replica["content"] != "retained" {
		t.Fatal("missing replica")
	}
	run(0, "", "remember", "--id", localID, "--expected-revision", "1", "--title", "After", "offline")
	if _, e = s.DB.Exec(ctx, "UPDATE agent_keys SET revoked_at=now() WHERE token_hash=$1", hashToken(key)); e != nil {
		t.Fatal(e)
	}
	run(0, "401", "sync")
	run(0, "replica blocked", "export")
	run(0, "401", "sync", "--recover-drafts")
	run(0, "replica blocked", "context", "--task", "retained")
	if _, e = s.DB.Exec(ctx, "UPDATE agent_keys SET revoked_at=NULL WHERE token_hash=$1", hashToken(key)); e != nil {
		t.Fatal(e)
	}
	run(1, "", "remember", "--id", serverID, "--expected-revision", "1", "--title", "After", "remote")
	run(1, "", "sync")
	run(0, "conflict", "sync")
	conflict := run(0, "", "status")["sync"].(map[string]any)["conflict"].(map[string]any)
	if conflict["id"] != localID || conflict["local_revision"] != float64(2) {
		t.Fatal(conflict)
	}
	if run(0, "", "export")["content"] != "offline" {
		t.Fatal("reauthorization must allow export before resolution")
	}
	run(0, "", "sync", "--take-remote", localID, "--expected-revision", "2")
	if _, e = s.DB.Exec(ctx, "UPDATE agent_keys SET scope='read' WHERE token_hash=$1", hashToken(key)); e != nil {
		t.Fatal(e)
	}
	run(0, "", "remember", "--id", localID, "--expected-revision", "3", "--title", "After", "pending")
	run(0, "write key", "sync")
	if _, e = s.Remember(ctx, ws.ID, core.RememberInput{Title: "Independent", Content: "independent"}); e != nil {
		t.Fatal(e)
	}
	info := run(0, "", "sync", "--pull-only")["sync"].(map[string]any)
	if info["awaiting_receipt"] != false || info["write_grant"] != false || info["pending"] != float64(1) {
		t.Fatal(info)
	}
	if run(0, "", "status")["memory_count"] != float64(2) {
		t.Fatal("read key missed unrelated update")
	}
	if run(0, "", "get", localID)["content"] != "pending" {
		t.Fatal("write refusal blocked read access")
	}
	if _, e = s.DB.Exec(ctx, "UPDATE agent_keys SET scope='write' WHERE token_hash=$1", hashToken(key)); e != nil {
		t.Fatal(e)
	}
	run(0, "", "sync")
	run(1, "", "sync")
	if run(1, "", "get", serverID)["content"] != "pending" {
		t.Fatal("pending upload lost")
	}

	draft := run(0, "", "remember", "--title", "draft", "unsent")["id"].(string)
	if e = s.RotateGeneration(ctx); e != nil {
		t.Fatal(e)
	}
	run(0, "generation changed", "sync")
	if run(0, "", "sync", "--recover-drafts")["memory"].(map[string]any)["id"] != draft {
		t.Fatal("recovery export missing draft")
	}
	run(0, "generation changed", "sync")
	run(0, "replica blocked", "get", draft)
	run(0, "replica blocked", "export")
	run(0, "replica blocked", "context", "--task", "independent")
	if run(0, "", "status")["sync"].(map[string]any)["needs_reset"] != true {
		t.Fatal("missing fence")
	}
	homes[1] = filepath.Join(t.TempDir(), "new")
	run(1, "", "init")
	fresh := run(1, "", "sync", "--origin", origin, "--workspace", ws.ID, "--lease-hours", "24")
	if fresh["sync"].(map[string]any)["lease_hours"] != float64(24) {
		t.Fatal("lease missing")
	}
	if run(1, "", "status")["memory_count"] != float64(2) {
		t.Fatal("unsafe bootstrap")
	}

	neverDelivered.Store(true)
	missing := run(1, "", "remember", "--title", "Never", "retained")["id"].(string)
	run(1, "503", "sync")
	scope := func(value string) {
		t.Helper()
		if _, err := s.DB.Exec(ctx, "UPDATE agent_keys SET scope=$2 WHERE token_hash=$1", hashToken(key), value); err != nil {
			t.Fatal(err)
		}
	}
	scope("read")
	if _, e = s.Remember(ctx, ws.ID, core.RememberInput{Title: "More", Content: "download"}); e != nil {
		t.Fatal(e)
	}
	result := run(1, "", "sync", "--pull-only")
	if result["received"] != float64(1) || result["sync"].(map[string]any)["awaiting_receipt"] != true {
		t.Fatal(result)
	}
	scope("write")
	if run(1, "", "sync")["sent"] != float64(1) || run(1, "", "get", missing)["content"] != "retained" {
		t.Fatal("uncertain create lost")
	}

	// The operation never reached the server, but a concurrent edit to its
	// remote ID did. A missing receipt must never authorize overwriting it.
	run(1, "", "sync")
	neverDelivered.Store(true)
	run(1, "", "remember", "--id", missing, "--expected-revision", "1", "--title", "Never", "local edit")
	run(1, "503", "sync")
	var remoteID string
	if e = s.DB.QueryRow(ctx, "SELECT id::text FROM memories WHERE workspace_id=$1 AND title='Never'", ws.ID).Scan(&remoteID); e != nil {
		t.Fatal(e)
	}
	if _, e = s.Remember(ctx, ws.ID, core.RememberInput{ID: remoteID, ExpectedRevision: 1, Title: "Never", Content: "other device"}); e != nil {
		t.Fatal(e)
	}
	scope("read")
	run(1, "unconfirmed delivery", "sync", "--pull-only")
	if run(1, "", "get", missing)["content"] != "local edit" {
		t.Fatal("draft overwritten")
	}
	scope("write")
	run(1, "conflict", "sync")
	run(1, "", "sync", "--take-remote", missing, "--expected-revision", "2")
	if run(1, "", "get", missing)["content"] != "other device" {
		t.Fatal("resolution lost")
	}
}
