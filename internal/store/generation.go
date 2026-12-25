package store

import (
	"context"
	"errors"

	"github.com/jackc/pgx/v5"
)

var ErrGeneration = errors.New("sync generation changed; bootstrap a new replica")

func (s *Store) Generation(ctx context.Context) (string, error) {
	var value string
	err := s.DB.QueryRow(ctx, "SELECT generation::text FROM sync_generation WHERE singleton").Scan(&value)
	return value, err
}

// RotateGeneration is an offline restore operation. Every data request holds
// a shared lock on this row until its page, receipt or mutation is committed.
func (s *Store) RotateGeneration(ctx context.Context) error {
	var value string
	return s.DB.QueryRow(ctx, "UPDATE sync_generation SET generation=gen_random_uuid() WHERE singleton RETURNING generation::text").Scan(&value)
}

func (s *Store) beginSync(ctx context.Context, generation string) (pgx.Tx, error) {
	tx, err := s.DB.Begin(ctx)
	if err != nil {
		return nil, err
	}
	var current string
	err = tx.QueryRow(ctx, "SELECT generation::text FROM sync_generation WHERE singleton FOR SHARE").Scan(&current)
	if err == nil && current != generation {
		err = ErrGeneration
	}
	if err != nil {
		tx.Rollback(ctx)
		return nil, err
	}
	return tx, nil
}

// Receipt never reserves an operation. A missing row cannot rule out a delayed push.
func (s *Store) Receipt(ctx context.Context, ws, generation, op string) (*int64, error) {
	tx, e := s.beginSync(ctx, generation)
	if e != nil {
		return nil, e
	}
	defer tx.Rollback(ctx)
	var rev *int64
	e = tx.QueryRow(ctx, "SELECT (SELECT revision FROM replica_receipts WHERE workspace=$1 AND operation=$2)", ws, op).Scan(&rev)
	if e != nil {
		return nil, e
	}
	return rev, tx.Commit(ctx)
}
