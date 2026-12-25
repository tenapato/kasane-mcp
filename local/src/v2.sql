CREATE TABLE history(
    memory TEXT NOT NULL REFERENCES memories(id), revision INTEGER NOT NULL,
    snapshot TEXT NOT NULL, PRIMARY KEY(memory,revision)
) STRICT;
CREATE TRIGGER save_version AFTER UPDATE OF revision ON memories WHEN new.deleted=0 AND old.deleted=0 BEGIN
    INSERT INTO history VALUES(old.id,old.revision,json_object('kind',old.kind,'title',old.title,
        'content',old.content,'source',old.source,'tags',json(old.tags),'updated_at',old.updated_at));
END;
CREATE TRIGGER purge_versions AFTER UPDATE OF deleted ON memories WHEN new.deleted=1 BEGIN
    DELETE FROM history WHERE memory=new.id;
END;
CREATE TABLE handoffs(workspace TEXT PRIMARY KEY REFERENCES workspaces(id), body TEXT NOT NULL, expires INTEGER NOT NULL) STRICT;
CREATE TABLE links(
    workspace TEXT PRIMARY KEY REFERENCES workspaces(id), origin TEXT NOT NULL,
    remote TEXT NOT NULL, owner TEXT NOT NULL, cursor INTEGER NOT NULL DEFAULT 0,
    last_ok INTEGER, UNIQUE(origin,remote)
) STRICT;
-- Compare the acknowledged local revision to the authored row to discover dirty records.
CREATE TABLE replicas(
    memory TEXT PRIMARY KEY REFERENCES memories(id), workspace TEXT NOT NULL REFERENCES links(workspace),
    remote_id TEXT NOT NULL, base INTEGER NOT NULL, acknowledged INTEGER NOT NULL,
    UNIQUE(workspace, remote_id)
) STRICT;
CREATE TABLE sending(
    workspace TEXT PRIMARY KEY REFERENCES links(workspace), memory TEXT NOT NULL,
    revision INTEGER NOT NULL, operation TEXT NOT NULL, remote_id TEXT NOT NULL
) STRICT;
CREATE TABLE defaults(workspace TEXT PRIMARY KEY REFERENCES workspaces(id),
    personal TEXT NOT NULL REFERENCES workspaces(id), CHECK(personal<>workspace)) STRICT;
PRAGMA user_version=2;
