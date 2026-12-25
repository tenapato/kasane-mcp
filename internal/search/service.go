package search

import (
	"context"
	"github.com/tenapato/kasane-mcp/internal/core"
)

type Repository interface {
	List(context.Context, string, core.SearchInput) (core.SearchResult, error)
	Rehydrate(context.Context, string, []core.Hit) ([]core.Memory, error)
}
type Index interface {
	Search(context.Context, string, core.SearchInput) ([]core.Hit, error)
}
type Service struct {
	Repo  Repository
	Index Index
}

func (s *Service) Search(ctx context.Context, workspace string, in core.SearchInput) (core.SearchResult, error) {
	if err := in.Validate(); err != nil {
		return core.SearchResult{}, err
	}
	if in.Query == "" {
		return s.Repo.List(ctx, workspace, in)
	}
	ranked := in
	var pending core.SearchResult
	if repo, ok := s.Repo.(interface {
		Pending(context.Context, string, core.SearchInput) (core.SearchResult, error)
	}); ok {
		var e error
		pending, e = repo.Pending(ctx, workspace, in)
		if e != nil {
			return core.SearchResult{}, e
		}
		ranked.Offset = max(0, in.Offset-pending.Total)
	}
	hits, err := s.Index.Search(ctx, workspace, ranked)
	if err != nil {
		out, e := s.Repo.List(ctx, workspace, in)
		out.Degraded = true
		return out, e
	}
	// Revalidate both candidate sets together after the index round trip.
	// A concurrent move, delete or edit invalidates even a pending hit.
	candidates := make([]core.Hit, 0, len(pending.Memories)+len(hits))
	for _, m := range pending.Memories {
		candidates = append(candidates, core.Hit{ID: m.ID, Revision: m.Revision})
	}
	candidates = append(candidates, hits...)
	current, err := s.Repo.Rehydrate(ctx, workspace, candidates)
	if err != nil {
		return core.SearchResult{}, err
	}
	memories := make([]core.Memory, 0, len(current))
	seen := map[string]bool{}
	for _, m := range current {
		if !seen[m.ID] && len(memories) < in.Limit {
			memories = append(memories, m)
			seen[m.ID] = true
		}
	}
	return core.SearchResult{Memories: memories, Total: len(memories)}, nil
}
