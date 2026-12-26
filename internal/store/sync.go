package store

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"github.com/jackc/pgx/v5"
	"github.com/tenapato/kasane-mcp/internal/core"
)

type Mutation struct {
	Operation string              `json:"operation"`
	ID        string              `json:"id"`
	Base      int64               `json:"base"`
	Delete    bool                `json:"delete"`
	Fields    *core.RememberInput `json:"fields,omitempty"`
}
type Event struct {
	ID       string       `json:"id"`
	Cursor   int64        `json:"cursor"`
	Revision int64        `json:"revision"`
	Removed  bool         `json:"removed"`
	Memory   *core.Memory `json:"memory,omitempty"`
}

// Changes reads a single snapshot. A later update moves the change forward in
// cursor order. Tombstones never expire, so cursor zero is also the bootstrap.
func (s *Store) Changes(ctx context.Context, ws, generation string, after int64) ([]Event, error) {
	if after < 0 {
		return nil, core.ErrInvalid
	}
	tx, e := s.beginSync(ctx, generation)
	if e != nil {
		return nil, e
	}
	defer tx.Rollback(ctx)
	if after > 0 {
		var ahead bool
		if err := tx.QueryRow(ctx, "SELECT change_no < $2 FROM workspaces WHERE id=$1", ws, after).Scan(&ahead); err != nil {
			return nil, mapErr(err)
		}
		if ahead {
			return nil, core.ErrConflict
		}
	}
	rows, e := tx.Query(ctx, `SELECT c.memory::text,c.cursor_no,c.revision,c.removed,
 CASE WHEN NOT c.removed THEN jsonb_build_object('title',m.title,'kind',m.kind,'content',m.content,'source',m.source,'tags',m.tags,'id',m.id,'workspace_id',m.workspace_id,'revision',m.revision,'created_at',m.created_at,'updated_at',m.updated_at) END
 FROM replica_changes c LEFT JOIN memories m ON m.workspace_id=c.workspace AND m.id=c.memory AND NOT m.deleted AND c.revision=m.revision
 WHERE c.workspace=$1 AND c.cursor_no>$2 ORDER BY c.cursor_no LIMIT 16`, ws, after)
	if e != nil {
		return nil, e
	}
	defer rows.Close()
	events := []Event{}
	size := 0
	for rows.Next() {
		var change Event
		var raw []byte
		if e = rows.Scan(&change.ID, &change.Cursor, &change.Revision, &change.Removed, &raw); e != nil {
			return nil, e
		}
		if !change.Removed {
			if e = json.Unmarshal(raw, &change.Memory); e != nil {
				return nil, e
			}
		}
		encoded, _ := json.Marshal(change)
		size += len(encoded)
		if size > 900000 && len(events) > 0 {
			break
		}
		events = append(events, change)
	}
	if e = rows.Err(); e != nil {
		return nil, e
	}
	rows.Close()
	if after == 0 || len(events) == 0 {
		_, e = tx.Exec(ctx, `UPDATE workspaces SET last_pull=now() WHERE id=$1 AND (last_pull IS NULL OR last_pull<now()-interval '1 minute')`, ws)
	}
	if e != nil {
		return nil, e
	}
	return events, tx.Commit(ctx)
}

func (s *Store) Push(ctx context.Context, ws, generation string, in Mutation) (int64, error) {
	if !core.ValidID(in.Operation) || !core.ValidID(in.ID) || in.Base < 0 || in.Delete != (in.Fields == nil) || in.Delete && in.Base == 0 {
		return 0, core.ErrInvalid
	}
	if v := in.Fields; v != nil {
		if v.ID != "" || v.ExpectedRevision != 0 || v.IdempotencyKey != "" {
			return 0, core.ErrInvalid
		}
		if e := v.Validate(); e != nil {
			return 0, e
		}
	}
	data, _ := json.Marshal(in)
	digest := sha256.Sum256(data)
	tx, e := s.beginSync(ctx, generation)
	if e != nil {
		return 0, e
	}
	defer tx.Rollback(ctx)
	if e = tx.QueryRow(ctx, "SELECT id FROM workspaces WHERE id=$1 FOR UPDATE", ws).Scan(new(string)); e != nil {
		return 0, mapErr(e)
	}
	var prev []byte
	var rev int64
	e = tx.QueryRow(ctx, "SELECT digest,revision FROM replica_receipts WHERE workspace=$1 AND operation=$2", ws, in.Operation).Scan(&prev, &rev)
	if e == nil {
		if !bytes.Equal(prev, digest[:]) {
			return 0, core.ErrConflict
		}
		return rev, nil
	}
	if !errors.Is(e, pgx.ErrNoRows) {
		return 0, e
	}
	op := "upsert"
	if in.Delete {
		op = "delete"
		e = tx.QueryRow(ctx, `UPDATE memories SET deleted=true,title='',content='',tags='{}',source='',indexed_revision=0,revision=revision+1,updated_at=now() WHERE workspace_id=$1 AND id=$2 AND revision=$3 AND NOT deleted RETURNING revision`, ws, in.ID, in.Base).Scan(&rev)
	} else {
		v := in.Fields
		if v.Kind != "memory" {
			var n int
			if e = tx.QueryRow(ctx, `SELECT count(*) FROM memories WHERE workspace_id=$1 AND id<>$2 AND NOT deleted AND kind<>'memory'`, ws, in.ID).Scan(&n); e != nil {
				return 0, e
			}
			if n >= 100 {
				return 0, core.ErrInvalid
			}
		}
		if in.Base == 0 {
			e = tx.QueryRow(ctx, `INSERT INTO memories(workspace_id,id,kind,title,content,tags,source) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING RETURNING revision`, ws, in.ID, v.Kind, v.Title, v.Content, v.Tags, v.Source).Scan(&rev)
		} else {
			e = tx.QueryRow(ctx, `UPDATE memories SET kind=$3,title=$4,content=$5,tags=$6,source=$7,revision=revision+1,updated_at=now() WHERE workspace_id=$1 AND id=$2 AND revision=$8 AND NOT deleted RETURNING revision`, ws, in.ID, v.Kind, v.Title, v.Content, v.Tags, v.Source, in.Base).Scan(&rev)
		}
	}
	if errors.Is(e, pgx.ErrNoRows) {
		return 0, core.ErrConflict
	}
	if e != nil {
		return 0, e
	}
	if e = s.outboxTx(ctx, tx, in.ID, op, rev); e != nil {
		return 0, e
	}
	if _, e = tx.Exec(ctx, "INSERT INTO replica_receipts VALUES($1,$2,$3,$4)", ws, in.Operation, digest[:], rev); e != nil {
		return 0, e
	}
	return rev, tx.Commit(ctx)
}

// Settle returns the accepted revision, or atomically seals the operation with
// a zero-revision receipt. The empty digest can never match a Push digest.
// Both paths lock the workspace first, so even a delayed create cannot revive
// a note after a client has discarded a cancelled send.
func (s *Store) Settle(ctx context.Context, ws, generation, op string) (int64, error) {
	if !core.ValidID(op) {
		return 0, core.ErrInvalid
	}
	tx, e := s.beginSync(ctx, generation)
	if e != nil {
		return 0, e
	}
	defer tx.Rollback(ctx)
	if e = tx.QueryRow(ctx, "SELECT id FROM workspaces WHERE id=$1 FOR UPDATE", ws).Scan(new(string)); e != nil {
		return 0, mapErr(e)
	}
	if _, e = tx.Exec(ctx, `INSERT INTO replica_receipts VALUES($1,$2,''::bytea,0) ON CONFLICT DO NOTHING`, ws, op); e != nil {
		return 0, e
	}
	var rev int64
	if e = tx.QueryRow(ctx, "SELECT revision FROM replica_receipts WHERE workspace=$1 AND operation=$2", ws, op).Scan(&rev); e != nil {
		return 0, e
	}
	return rev, tx.Commit(ctx)
}
