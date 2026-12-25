CREATE TABLE archived(memory TEXT PRIMARY KEY REFERENCES memories(id)) STRICT;
CREATE TABLE allowed_sources(workspace TEXT REFERENCES workspaces(id), source TEXT REFERENCES workspaces(id),
    PRIMARY KEY(workspace,source),CHECK(workspace<>source)) STRICT;
CREATE TRIGGER clear_archive AFTER UPDATE OF deleted ON memories WHEN new.deleted=1 BEGIN
    DELETE FROM archived WHERE memory=new.id;
END;
PRAGMA user_version=3;
