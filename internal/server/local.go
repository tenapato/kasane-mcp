package server

import (
	"context"
	"errors"
	"github.com/modelcontextprotocol/go-sdk/mcp"
	"github.com/tenapato/kasane-mcp/internal/core"
	"github.com/tenapato/kasane-mcp/internal/decision"
	"github.com/tenapato/kasane-mcp/internal/store"
	"net/http"
	"sort"
	"strings"
	"time"
)

type syncRequest struct {
	Receipt    string          `json:"receipt"`
	Protocol   int             `json:"protocol"`
	Hello      bool            `json:"hello"`
	Generation string          `json:"generation"`
	Settle     string          `json:"settle,omitempty"`
	Owner      string          `json:"owner"`
	After      int64           `json:"after"`
	Push       *store.Mutation `json:"push,omitempty"`
}

func (a *App) sync(w http.ResponseWriter, r *http.Request) {
	var req syncRequest
	if !decode(w, r, &req) {
		return
	}
	id, e := a.workspacePrincipal(r.Context(), r.PathValue("workspace"), req.Push != nil || req.Settle != "")
	if e != nil {
		a.failure(w, e)
		return
	}
	if req.Owner != id.Username && (req.Owner != "" || req.Push != nil || req.Settle != "") {
		a.failure(w, errForbidden)
		return
	}
	if req.Protocol != 2 {
		fail(w, 426, "sync protocol 2 required")
		return
	}
	result := map[string]any{"protocol": 2, "workspace": id.Workspace, "owner": id.Username, "writable": id.Scope == "write", "generation": req.Generation}
	switch {
	case req.Receipt != "" && (!core.ValidID(req.Receipt) || req.Push != nil || req.Settle != "" || req.Hello):
		e = core.ErrInvalid
	case req.Hello:
		if req.Push != nil || req.Settle != "" || req.After != 0 {
			a.failure(w, core.ErrInvalid)
			return
		}
		result["generation"], e = a.store.Generation(r.Context())
	case req.Owner == "" || req.Generation == "":
		e = store.ErrGeneration
	case req.Receipt != "":
		result["revision"], e = a.store.Receipt(r.Context(), id.Workspace, req.Generation, req.Receipt)
	case req.Settle != "":
		if !core.ValidID(req.Settle) || req.Push != nil {
			a.failure(w, core.ErrInvalid)
			return
		}
		result["revision"], e = a.store.Settle(r.Context(), id.Workspace, req.Generation, req.Settle)
	case req.Push != nil:
		result["revision"], e = a.store.Push(r.Context(), id.Workspace, req.Generation, *req.Push)
	default:
		result["events"], e = a.store.Changes(r.Context(), id.Workspace, req.Generation, req.After)
	}
	if errors.Is(e, store.ErrGeneration) {
		fail(w, 412, e.Error())
		return
	}
	if e != nil {
		a.failure(w, e)
		return
	}
	respond(w, 200, result)
}

type startInput struct {
	Workspace string          `json:"workspace_id,omitempty"`
	Task      string          `json:"task"`
	Budget    int             `json:"character_budget,omitempty"`
	Paths     []string        `json:"paths,omitempty"`
	Rules     []ruleReference `json:"rules,omitempty"`
}
type taskResult struct {
	Advice *decision.Response `json:"advice,omitempty"`
	core.ContextResult
	Matches   []string `json:"matched_ids"`
	Selection string   `json:"selection"`
}

func (a *App) start(ctx context.Context, in startInput) (taskResult, error) {
	var out taskResult
	id, e := a.workspacePrincipal(ctx, in.Workspace, false)
	if e != nil {
		return out, e
	}
	n, e := budget(in.Budget)
	if e != nil {
		return out, e
	}
	query := strings.TrimSpace(in.Task)
	if len(query) > 2048 || len(in.Rules) > 64 {
		return out, core.ErrInvalid
	}
	if len(in.Rules) == 0 {
		return a.simpleTask(ctx, id.Workspace, query, n, true)
	}
	// Fetch lexical hits and conventions together, including unindexed edits.
	notes, profile, e := a.store.Task(ctx, id.Workspace, query)
	if e != nil {
		return out, e
	}
	out.Selection = "postgres"
	required := 0
	// Resolve only practices present in this snapshot. Pin exact revisions
	// before sending any explicitly selected candidates to Kaname.
	practices := map[string]int64{}
	for _, m := range profile {
		if m.Kind == "practice" {
			practices[m.ID] = m.Revision
		}
	}
	priority := map[string]int{}
	for i, ref := range in.Rules {
		revision, ok := practices[ref.ID]
		if !ok {
			return out, core.ErrInvalid
		}
		delete(practices, ref.ID)
		if ref.ExpectedRevision != 0 && revision != ref.ExpectedRevision {
			return out, core.ErrConflict
		}
		in.Rules[i].ExpectedRevision = revision
		if ref.Required {
			priority[ref.ID] = 2
		}
	}
	limited, cancel := context.WithTimeout(ctx, 300*time.Millisecond)
	selection, err := a.relevance(limited, id.Workspace, relevanceInput{Task: query, Paths: in.Paths, Rules: in.Rules})
	cancel()
	out.Selection = "fallback"
	if err == nil {
		out.Selection = selection.Mode
		out.Advice = &selection.Response
		for _, d := range selection.Decisions {
			if d.Include && priority[d.RuleID] == 0 {
				priority[d.RuleID] = 1
			}
		}
	}
	sort.SliceStable(profile, func(i, j int) bool { return priority[profile[i].ID] > priority[profile[j].ID] })
	for _, m := range profile {
		if priority[m.ID] == 2 {
			required++
		}
	}
	out.ContextResult, out.Matches = packTask(notes, profile, required, n)
	notes = notes[:min(50, len(notes))]
	a.recordContextUsage(ctx, id.Workspace, append(notes, profile...), out.ContextResult)
	a.store.Observe(ctx, id.Workspace, out.MemoryIDs, query != "" && len(notes) == 0)
	return out, nil
}
func (a *App) startHTTP(w http.ResponseWriter, r *http.Request) {
	var in startInput
	if !decode(w, r, &in) {
		return
	}
	result, e := a.start(r.Context(), in)
	if e != nil {
		a.failure(w, e)
		return
	}
	respond(w, 200, result)
}
func (a *App) addStart(s *mcp.Server) {
	mcp.AddTool(s, &mcp.Tool{Name: "kasane_start", Description: "Get matching notes and the development profile in one call. Only explicit rules opt into Kaname ranking."}, func(ctx context.Context, r *mcp.CallToolRequest, in startInput) (*mcp.CallToolResult, taskResult, error) {
		result, e := a.start(ctx, in)
		return nil, result, toolError(e)
	})
}
func (a *App) quality(w http.ResponseWriter, r *http.Request) {
	report, e := a.store.Quality(r.Context(), r.PathValue("workspace"))
	if e != nil {
		a.failure(w, e)
		return
	}
	respond(w, 200, struct {
		store.QualityReport
		Reader map[string]any `json:"reader,omitempty"`
	}{report, a.reader.stats(r.PathValue("workspace"))})
}

// packTask receives only authorized, ranked rows. Required practices lead the profile.
func packTask(notes, profile []core.Memory, requiredCount, n int) (core.ContextResult, []string) {
	overflow := len(notes) > 50
	notes = notes[:min(len(notes), 50)]
	required := profile[:requiredCount]
	reserve := min(int(fullContextCharacters(profile))+2, n/3)
	if len(profile) == 0 {
		reserve = 0
	}
	if len(required) > 0 {
		reserve = min(n, max(reserve, int(fullContextCharacters(required))+2))
	}
	part := core.PackContext(notes, n-reserve)
	if len(part.MemoryIDs) < len(notes) {
		part.Truncated = true
	}
	matches := part.MemoryIDs
	if part.Truncated && part.Characters > 0 && len(profile) > 0 && n-part.Characters >= 2 {
		part.Text += "\n\n"
		part.Characters += 2
	}
	tail := core.PackContext(profile, n-part.Characters)
	return core.ContextResult{Text: part.Text + tail.Text, Characters: part.Characters + tail.Characters,
		MemoryIDs: append(part.MemoryIDs, tail.MemoryIDs...), Truncated: overflow || part.Truncated || tail.Truncated || len(tail.MemoryIDs) < len(profile)}, matches
}

// previewTask uses the owner route's workspace grant. A rehearsal is neither
// an agent observation nor a reason to send task text to an external ranker.
func (a *App) previewTask(w http.ResponseWriter, r *http.Request) {
	var in struct {
		Task   string `json:"task"`
		Budget int    `json:"character_budget"`
	}
	if !decode(w, r, &in) {
		return
	}
	n, e := budget(in.Budget)
	in.Task = strings.TrimSpace(in.Task)
	if e != nil || len(in.Task) > 2048 || in.Task == "" {
		a.failure(w, core.ErrInvalid)
		return
	}
	result, e := a.simpleTask(r.Context(), r.PathValue("workspace"), in.Task, n, false)
	if e != nil {
		a.failure(w, e)
		return
	}
	w.Header().Set("Cache-Control", "no-store")
	respond(w, 200, result)
}
