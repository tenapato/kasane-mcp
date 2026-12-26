ALTER TABLE links ADD COLUMN generation TEXT;
ALTER TABLE links ADD COLUMN needs_reset INTEGER NOT NULL DEFAULT 0;
UPDATE links SET needs_reset=1;
ALTER TABLE links ADD COLUMN last_pull INTEGER;
ALTER TABLE links ADD COLUMN last_contact INTEGER;
ALTER TABLE links ADD COLUMN writable INTEGER;
ALTER TABLE links ADD COLUMN conflict TEXT;
ALTER TABLE links ADD COLUMN lease_hours INTEGER NOT NULL DEFAULT 0 CHECK(lease_hours BETWEEN 0 AND 720);
CREATE TABLE trial(
    workspace TEXT NOT NULL REFERENCES workspaces(id),
    session TEXT NOT NULL, agent TEXT NOT NULL, outcome TEXT NOT NULL,
    citation TEXT REFERENCES memories(id), revision INTEGER, elapsed_ms INTEGER,
    recorded INTEGER NOT NULL DEFAULT(unixepoch()), PRIMARY KEY(workspace,session)
) STRICT;
CREATE TRIGGER clear_citations AFTER UPDATE OF deleted ON memories WHEN new.deleted=1 BEGIN
    UPDATE trial SET citation=NULL,revision=NULL WHERE citation=new.id;
END;
CREATE TABLE imports(
    memory TEXT PRIMARY KEY REFERENCES memories(id), root BLOB NOT NULL,
    file TEXT NOT NULL, digest TEXT NOT NULL, reviewed INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TRIGGER forget_import AFTER UPDATE OF deleted ON memories WHEN new.deleted=1 BEGIN
    DELETE FROM imports WHERE memory=new.id;
END;
PRAGMA user_version=5;
