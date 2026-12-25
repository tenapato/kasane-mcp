package store

import (
	"context"
	"github.com/tenapato/kasane-mcp/internal/core"
	"time"
)

// Task includes a possible 51st note to signal overflow to the packer.
func (s *Store) Task(ctx context.Context, ws, task string) (notes, profile []core.Memory, err error) {
	rows, e := s.DB.Query(ctx, `WITH selected AS (
 (SELECT `+memCols+`,ts_rank(search_vector,websearch_to_tsquery('simple',$2)) AS score
 FROM memories WHERE workspace_id=$1 AND NOT deleted AND kind='memory' AND $2<>'' AND search_vector @@ websearch_to_tsquery('simple',$2)
 ORDER BY score DESC,updated_at DESC,id LIMIT 51)
 UNION ALL SELECT `+memCols+`,0 FROM memories WHERE workspace_id=$1 AND NOT deleted AND kind<>'memory'
 ) SELECT * FROM selected ORDER BY score DESC,kind,title,id`, ws, task)
	if e != nil {
		return nil, nil, e
	}
	defer rows.Close()
	for rows.Next() {
		var m core.Memory
		var indexed bool
		if e = rows.Scan(&m.Kind, &m.ID, &m.WorkspaceID, &m.Title, &m.Content, &m.Tags, &m.Source, &m.Revision, &m.IndexedRevision, &indexed, &m.CreatedAt, &m.UpdatedAt, &m.Deleted, &m.Score); e != nil {
			return nil, nil, e
		}
		if m.Kind == "memory" {
			notes = append(notes, m)
		} else {
			profile = append(profile, m)
		}
	}
	return notes, profile, rows.Err()
}

func (s *Store) Observe(ctx context.Context, ws string, ids []string, miss bool) {
	ctx, cancel := context.WithTimeout(ctx, 100*time.Millisecond)
	defer cancel()
	_, _ = s.DB.Exec(ctx, `WITH seen AS (
 INSERT INTO memory_reads SELECT workspace_id,id,1,now() FROM memories WHERE workspace_id=$1 AND id=ANY($2::uuid[]) AND NOT deleted ORDER BY id
 ON CONFLICT(workspace,memory) DO UPDATE SET reads=memory_reads.reads+1,last_read=now())
 INSERT INTO task_counts VALUES($1,1,$3::boolean::int) ON CONFLICT(workspace) DO UPDATE SET calls=task_counts.calls+1,misses=task_counts.misses+excluded.misses`, ws, ids, miss)
}

type QualityReport struct {
	Calls    int64         `json:"calls"`
	Misses   int64         `json:"misses"`
	Unseen   int64         `json:"unseen"`
	Stale    int64         `json:"stale"`
	LastPull *time.Time    `json:"last_pull"`
	Review   []core.Memory `json:"review"`
}

func (s *Store) Quality(ctx context.Context, ws string) (q QualityReport, e error) {
	e = s.DB.QueryRow(ctx, `SELECT coalesce(t.calls,0),coalesce(t.misses,0),w.last_pull,
 count(m.id) FILTER (WHERE r.memory IS NULL),count(m.id) FILTER (WHERE m.updated_at<now()-interval '90 days')
 FROM workspaces w LEFT JOIN task_counts t ON w.id=t.workspace
 LEFT JOIN memories m ON m.workspace_id=w.id AND NOT m.deleted
 LEFT JOIN memory_reads r ON r.workspace=w.id AND r.memory=m.id
 WHERE w.id=$1 GROUP BY w.id,t.calls,t.misses`, ws).Scan(&q.Calls, &q.Misses, &q.LastPull, &q.Unseen, &q.Stale)
	if e != nil {
		return
	}
	rows, err := s.DB.Query(ctx, `SELECT `+memCols+` FROM memories m WHERE workspace_id=$1 AND NOT deleted
 AND (updated_at<now()-interval '90 days' OR NOT EXISTS(SELECT FROM memory_reads WHERE workspace=$1 AND memory=m.id))
 ORDER BY updated_at,id LIMIT 5`, ws)
	if err != nil {
		return q, err
	}
	defer rows.Close()
	q.Review = []core.Memory{}
	for rows.Next() {
		m, err := scanMemory(rows)
		if err != nil {
			return q, err
		}
		q.Review = append(q.Review, m)
	}
	return q, rows.Err()
}
