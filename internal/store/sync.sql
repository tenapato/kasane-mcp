-- Per-workspace increments serialize at commit. Only the newest state for each
-- memory is needed. No authored text is copied into the feed or receipts.
ALTER TABLE workspaces ADD COLUMN IF NOT EXISTS change_no bigint NOT NULL DEFAULT 0;
ALTER TABLE workspaces ADD COLUMN IF NOT EXISTS last_pull timestamptz;
CREATE TABLE IF NOT EXISTS replica_changes (
    workspace uuid REFERENCES workspaces(id), memory uuid NOT NULL,
    cursor_no bigint NOT NULL, revision bigint NOT NULL, removed boolean NOT NULL,
    PRIMARY KEY(workspace,memory), UNIQUE(workspace,cursor_no)
);
CREATE TABLE IF NOT EXISTS replica_receipts (
    workspace uuid REFERENCES workspaces(id), operation uuid NOT NULL,
    digest bytea NOT NULL, revision bigint NOT NULL, PRIMARY KEY(workspace,operation)
);
CREATE TABLE IF NOT EXISTS memory_reads (
    workspace uuid REFERENCES workspaces(id), memory uuid NOT NULL, reads bigint NOT NULL,
    last_read timestamptz NOT NULL, PRIMARY KEY(workspace,memory)
);
CREATE TABLE IF NOT EXISTS task_counts (
    workspace uuid PRIMARY KEY REFERENCES workspaces(id), calls bigint NOT NULL, misses bigint NOT NULL
);
CREATE OR REPLACE FUNCTION replica_event(w uuid, m uuid, r bigint, gone boolean) RETURNS void LANGUAGE plpgsql AS $$
DECLARE c bigint;
BEGIN
    UPDATE workspaces SET change_no=change_no+1 WHERE id=w RETURNING change_no INTO c;
    INSERT INTO replica_changes VALUES(w,m,c,r,gone)
    ON CONFLICT(workspace,memory) DO UPDATE SET cursor_no=c,revision=r,removed=gone;
    IF gone THEN DELETE FROM memory_reads WHERE workspace=w AND memory=m; END IF;
END $$;
CREATE OR REPLACE FUNCTION track_replica() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='UPDATE' AND OLD.workspace_id<>NEW.workspace_id THEN
        PERFORM replica_event(OLD.workspace_id,NEW.id,NEW.revision,true);
    END IF;
    PERFORM replica_event(NEW.workspace_id,NEW.id,NEW.revision,NEW.deleted);
    RETURN NEW;
END $$;
CREATE OR REPLACE TRIGGER replica_mutation AFTER INSERT OR UPDATE OF revision ON memories
FOR EACH ROW EXECUTE FUNCTION track_replica();
INSERT INTO replica_changes
SELECT workspace_id,id,row_number() OVER (PARTITION BY workspace_id ORDER BY id),revision,deleted FROM memories WHERE NOT EXISTS(SELECT FROM replica_changes);
UPDATE workspaces w SET change_no=coalesce((SELECT max(cursor_no) FROM replica_changes WHERE workspace=w.id),0);
INSERT INTO schema_version VALUES(6);
