package store

import (
	"context"
	"errors"
	"github.com/tenapato/kasane-mcp/internal/core"
	"testing"
)

func TestReplicaLifecycle(t *testing.T) {
	s := testStore(t)
	ctx := context.Background()
	gen, err := s.Generation(ctx)
	if err != nil {
		t.Fatal(err)
	}
	w, _ := s.CreateWorkspace(ctx, "first")
	other, _ := s.CreateWorkspace(ctx, "second")
	in := Mutation{Operation: core.UUID(), ID: core.UUID(), Fields: &core.RememberInput{Title: "Test", Content: "migrations"}}
	for range 2 {
		if v, e := s.Push(ctx, w.ID, gen, in); e != nil || v != 1 {
			t.Fatal(v, e)
		}
	}
	in.Fields.Title = "changed"
	if _, e := s.Push(ctx, w.ID, gen, in); !errors.Is(e, core.ErrConflict) {
		t.Fatal(e)
	}
	in.Operation = core.UUID()
	in.Base = 1
	if v, e := s.Push(ctx, w.ID, gen, in); e != nil || v != 2 {
		t.Fatal(v, e)
	}
	notes, _, e := s.Task(ctx, w.ID, "migrations")
	if e != nil || len(notes) != 1 {
		t.Fatal(notes, e)
	}
	s.Observe(ctx, w.ID, []string{in.ID}, false)
	report, e := s.Quality(ctx, w.ID)
	if e != nil || report.Calls != 1 || report.Unseen != 0 {
		t.Fatal(report, e)
	}
	if _, e = s.Move(ctx, w.ID, other.ID, in.ID, 2); e != nil {
		t.Fatal(e)
	}
	src, e := s.Changes(ctx, w.ID, gen, 0)
	if e != nil || len(src) != 1 || !src[0].Removed || src[0].Memory != nil || src[0].Cursor != 3 {
		t.Fatal(src, e)
	}
	dst, e := s.Changes(ctx, other.ID, gen, 0)
	if e != nil || len(dst) != 1 || dst[0].Memory.Title != "changed" {
		t.Fatal(dst, e)
	}
	remove := Mutation{Operation: core.UUID(), ID: in.ID, Base: 2, Delete: true}
	if _, e = s.Push(ctx, other.ID, gen, remove); !errors.Is(e, core.ErrConflict) {
		t.Fatal(e)
	}
	remove.Base = 3
	for range 2 {
		if v, e := s.Push(ctx, other.ID, gen, remove); e != nil || v != 4 {
			t.Fatal(v, e)
		}
	}
	page, e := s.Changes(ctx, other.ID, gen, dst[0].Cursor)
	if e != nil || len(page) != 1 || !page[0].Removed || page[0].Memory != nil {
		t.Fatal(page, e)
	}
}

func TestSettleFencesDelayedPush(t *testing.T) {
	s := testStore(t)
	ctx := context.Background()
	gen, err := s.Generation(ctx)
	if err != nil {
		t.Fatal(err)
	}
	w, e := s.CreateWorkspace(ctx, "lost request")
	if e != nil {
		t.Fatal(e)
	}
	in := Mutation{Operation: core.UUID(), ID: core.UUID(), Fields: &core.RememberInput{Title: "draft", Content: "cancelled"}}
	if _, e = s.Changes(ctx, w.ID, gen, 100); !errors.Is(e, core.ErrConflict) {
		t.Fatal("future cursor accepted", e)
	}
	release := make(chan struct{})
	done := make(chan error, 1)
	go func() { <-release; _, e := s.Push(ctx, w.ID, gen, in); done <- e }()
	rev, e := s.Settle(ctx, w.ID, gen, in.Operation)
	close(release)
	if e != nil || rev != 0 {
		t.Fatal(rev, e)
	}
	if e = <-done; !errors.Is(e, core.ErrConflict) {
		t.Fatal("delayed operation not cancelled", e)
	}
	page, e := s.Changes(ctx, w.ID, gen, 0)
	if e != nil || len(page) != 0 {
		t.Fatal(page, e)
	}
	in.Operation = core.UUID()
	if _, e = s.Push(ctx, w.ID, gen, in); e != nil {
		t.Fatal(e)
	}
	if rev, e = s.Settle(ctx, w.ID, gen, in.Operation); e != nil || rev != 1 {
		t.Fatal(rev, e)
	}
}

func TestRestoreFencesEveryOperation(t *testing.T) {
	s := testStore(t)
	ctx := context.Background()
	old, e := s.Generation(ctx)
	if e != nil {
		t.Fatal(e)
	}
	w, e := s.CreateWorkspace(ctx, "Restore")
	if e != nil {
		t.Fatal(e)
	}
	in := Mutation{Operation: core.UUID(), ID: core.UUID(), Fields: &core.RememberInput{Title: "sample", Content: "old"}}
	if _, e = s.Push(ctx, w.ID, old, in); e != nil {
		t.Fatal(e)
	}
	if e = s.RotateGeneration(ctx); e != nil {
		t.Fatal(e)
	}
	for _, bad := range []string{"", old} {
		for _, cursor := range []int64{0, 1} {
			if _, e = s.Changes(ctx, w.ID, bad, cursor); !errors.Is(e, ErrGeneration) {
				t.Fatal(e)
			}
		}
		if _, e = s.Push(ctx, w.ID, bad, in); !errors.Is(e, ErrGeneration) {
			t.Fatal(e)
		}
		if _, e = s.Settle(ctx, w.ID, bad, in.Operation); !errors.Is(e, ErrGeneration) {
			t.Fatal(e)
		}
		in.ID = core.UUID()
		in.Operation = core.UUID()
		if _, e = s.Settle(ctx, w.ID, bad, in.Operation); !errors.Is(e, ErrGeneration) {
			t.Fatal(e)
		}
		if _, e = s.Push(ctx, w.ID, bad, in); !errors.Is(e, ErrGeneration) {
			t.Fatal(e)
		}
	}
	fresh, e := s.Generation(ctx)
	if e != nil {
		t.Fatal(e)
	}
	if page, e := s.Changes(ctx, w.ID, fresh, 0); e != nil || len(page) != 1 {
		t.Fatal(page, e)
	}
	if _, e = s.Push(ctx, w.ID, fresh, in); e != nil {
		t.Fatal(e)
	}
}
