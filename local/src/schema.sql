CREATE TABLE workspaces (
    id TEXT PRIMARY KEY NOT NULL
) STRICT;
CREATE TABLE bindings (
    root BLOB PRIMARY KEY NOT NULL,
    git_identity TEXT NOT NULL,
    workspace TEXT NOT NULL REFERENCES workspaces(id)
) STRICT;
CREATE TABLE memories (
    rowid INTEGER PRIMARY KEY,
    id TEXT UNIQUE NOT NULL,
    workspace TEXT NOT NULL REFERENCES workspaces(id),
    kind TEXT NOT NULL CHECK (kind IN ('memory','stack','practice')),
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    source TEXT NOT NULL,
    tags TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    retry_key TEXT,
    deleted INTEGER NOT NULL DEFAULT 0,
    UNIQUE (workspace, retry_key)
) STRICT;
CREATE INDEX profile ON memories(workspace, kind, title, id) WHERE deleted=0;
CREATE INDEX recent ON memories(workspace, updated_at DESC, id DESC) WHERE deleted=0;

CREATE VIRTUAL TABLE search USING fts5(title, content, tags);
CREATE TRIGGER memory_insert AFTER INSERT ON memories WHEN new.deleted=0 BEGIN
    INSERT INTO search(rowid,title,content,tags)
    VALUES (new.rowid,new.title,new.content,(SELECT group_concat(value,' ') FROM json_each(new.tags)));
END;
CREATE TRIGGER memory_update AFTER UPDATE ON memories BEGIN
    DELETE FROM search WHERE rowid=old.rowid;
    INSERT INTO search(rowid,title,content,tags)
    SELECT new.rowid,new.title,new.content,(SELECT group_concat(value,' ') FROM json_each(new.tags))
    WHERE new.deleted=0;
END;
PRAGMA user_version=1;
