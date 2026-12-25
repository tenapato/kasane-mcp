use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};
use serde_json::{Value, json};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use unicode_general_category::get_general_category;
use uuid::Uuid;

pub fn worktree() -> Result<PathBuf> {
    let cwd = env::current_dir()?.canonicalize()?;
    for dir in cwd.ancestors() {
        match dir.join(".git").symlink_metadata() {
            Ok(_) => return Ok(dir.to_owned()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        }
    }
    bail!("run inside a Git worktree")
}

fn private(path: &Path, directory: bool) -> Result<()> {
    let m = path.symlink_metadata()?;
    ensure!(
        if directory {
            m.is_dir()
        } else {
            m.is_file() && m.nlink() == 1
        },
        "unexpected file type for {}",
        path.display()
    );
    ensure!(
        m.uid() == rustix::process::geteuid().as_raw() && m.mode() & 0o077 == 0,
        "expected private user-owned path: {}",
        path.display()
    );
    Ok(())
}

pub fn open(root: &Path, init: bool) -> Result<Connection> {
    let dir = match env::var_os("KASANE_LOCAL_HOME") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env::var_os("HOME").context("HOME is unset")?).join(".kasane-local"),
    };
    ensure!(dir.is_absolute(), "storage directory must be absolute");
    let parent = dir
        .parent()
        .context("missing parent directory")?
        .canonicalize()?;
    ensure!(
        !parent
            .join(dir.file_name().context("invalid directory")?)
            .starts_with(root),
        "keep local storage outside this worktree"
    );
    if init && !dir.try_exists()? {
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
    }
    private(&dir, true).context("check storage permissions or run init")?;
    let path = dir.join("memory.sqlite3");
    if init {
        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
        {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
    }
    private(&path, false)?;
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
    Ok(db)
}

// A linked worktree or submodule stores a gitdir pointer in a regular file.
fn git_identity(root: &Path) -> Result<String> {
    let path = root.join(".git");
    let m = path.symlink_metadata()?;
    let mut identity = format!("{}:{}", m.dev(), m.ino());
    if m.is_file() {
        let mut buf = Vec::new();
        fs::File::open(&path)?.take(8193).read_to_end(&mut buf)?;
        ensure!(buf.len() <= 8192, "invalid Git marker");
        let pointer = buf
            .strip_prefix(b"gitdir: ")
            .context("invalid gitdir pointer")?;
        let pointer = pointer.strip_suffix(b"\n").unwrap_or(pointer);
        let pointer = pointer.strip_suffix(b"\r").unwrap_or(pointer);
        ensure!(
            !pointer.is_empty() && !pointer.contains(&b'\n'),
            "invalid gitdir pointer"
        );
        let dir = root
            .join(std::ffi::OsStr::from_bytes(pointer))
            .canonicalize()?;
        let target = dir.metadata()?;
        ensure!(target.is_dir(), "invalid gitdir target");
        identity.push_str(&format!(":{}:{}", target.dev(), target.ino()));
    } else {
        ensure!(m.is_dir(), "invalid Git marker");
    }
    Ok(identity)
}

// None is a lookup. Some(None) creates a workspace if unbound.
pub fn resolve(db: &Connection, root: &Path, init: Option<Option<String>>) -> Result<String> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    match version {
        0 if init.is_some() => db.execute_batch(include_str!("schema.sql"))?,
        1..=5 => {}
        _ => bail!("unsupported local schema version {version}"),
    }
    if version < 2 {
        db.execute_batch(include_str!("v2.sql"))?;
    }
    if version < 3 {
        db.execute_batch(include_str!("v3.sql"))?;
    }
    if version < 4 {
        db.execute_batch(include_str!("v4.sql"))?;
    }
    if version < 5 {
        db.execute_batch(include_str!("v5.sql"))?;
    }
    let identity = git_identity(root)?;
    let path = root.as_os_str().as_encoded_bytes();
    let current: Option<(String, String)> = db
        .query_row(
            "SELECT workspace,git_identity FROM bindings WHERE root=?",
            [path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((ws, prior)) = current {
        ensure!(
            identity == prior,
            "Git marker changed; refusing to reuse this binding"
        );
        if let Some(Some(request)) = init {
            ensure!(
                ws == request,
                "worktree is already bound to a different workspace"
            );
        }
        return Ok(ws);
    }
    let ws = match init.context("unbound worktree; run init")? {
        Some(ws) => {
            ensure!(
                db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM workspaces WHERE id=?)",
                    [&ws],
                    |r| r.get::<_, bool>(0)
                )?,
                "unknown local workspace"
            );
            ws
        }
        None => {
            let ws = Uuid::new_v4().to_string();
            db.execute("INSERT INTO workspaces VALUES (?)", [&ws])?;
            ws
        }
    };
    db.execute(
        "INSERT INTO bindings VALUES (?,?,?)",
        params![path, identity, ws],
    )?;
    Ok(ws)
}

#[derive(serde::Deserialize, serde::Serialize)]
pub struct Fields {
    pub kind: String,
    pub title: String,
    pub content: String,
    pub source: String,
    pub tags: Vec<String>,
}

impl Fields {
    pub fn normalize(mut self) -> Result<Self> {
        self.title = self.title.trim().to_owned();
        ensure!(
            (1..=240).contains(&self.title.len()),
            "expected title of 1-240 bytes"
        );
        ensure!(
            !self.content.trim().is_empty() && self.content.len() <= 65536,
            "expected nonblank content up to 65536 bytes"
        );
        ensure!(
            self.title
                .chars()
                .chain(self.content.chars())
                .any(|c| matches!(
                    get_general_category(c).abbreviation().as_bytes()[0],
                    b'L' | b'N'
                )),
            "expected searchable words"
        );
        ensure!(
            self.source.len() <= 2048 && self.tags.len() <= 32,
            "too much metadata"
        );
        let mut tags = Vec::new();
        for t in self.tags {
            let tag: String = t
                .trim()
                .chars()
                .map(|c| c.to_lowercase().next().unwrap())
                .collect();
            ensure!(tag.len() <= 64, "tag exceeds 64 bytes");
            if !tag.is_empty() && !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        self.tags = tags;
        Ok(self)
    }
}

pub fn remember(
    db: &Connection,
    ws: &str,
    input: Fields,
    id: Option<Uuid>,
    rev: Option<i64>,
    key: Option<String>,
) -> Result<String> {
    let key = key.filter(|s| !s.is_empty());
    let tags = serde_json::to_string(&input.tags)?;
    if let Some(k) = &key {
        ensure!(k.len() <= 128, "retry key exceeds 128 bytes");
        let existing: Option<(String, bool)> = db
            .query_row(
                "SELECT id, deleted=0 AND kind=? AND title=? AND content=?
                    AND source=? AND tags=? FROM memories WHERE workspace=? AND retry_key=?",
                params![
                    input.kind,
                    input.title,
                    input.content,
                    input.source,
                    tags,
                    ws,
                    k
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((id, same)) = existing {
            ensure!(same, "retry key conflict");
            return Ok(id);
        }
    }
    let editing = id.is_some();
    let id = id.unwrap_or_else(Uuid::new_v4).to_string();
    if input.kind != "memory" {
        let count: i64 = db.query_row(
            "SELECT count(*) FROM memories WHERE workspace=? AND deleted=0
             AND kind IN ('stack','practice') AND id<>?",
            params![ws, id],
            |r| r.get(0),
        )?;
        ensure!(count < 100, "profile limit is 100");
    }
    if editing {
        let n = db.execute(
            "UPDATE memories SET kind=?,title=?,content=?,source=?,tags=?,
             revision=revision+1,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
             WHERE workspace=? AND id=? AND revision=? AND deleted=0",
            params![
                input.kind,
                input.title,
                input.content,
                input.source,
                tags,
                ws,
                id,
                rev
            ],
        )?;
        ensure!(n == 1, "memory missing or revision conflict");
    } else {
        db.execute(
            "INSERT INTO memories (id,workspace,kind,title,content,source,tags,retry_key)
             VALUES (?,?,?,?,?,?,?,?)",
            params![
                id,
                ws,
                input.kind,
                input.title,
                input.content,
                input.source,
                tags,
                key
            ],
        )?;
    }
    Ok(id)
}

const LIVE: &str = "SELECT id,workspace,kind,title,content,source,tags,revision,created_at,updated_at FROM memories WHERE workspace=? AND deleted=0";
fn record(row: &Row) -> Result<Value> {
    let tags: Vec<String> = serde_json::from_str(&row.get::<_, String>(6)?)?;
    Ok(json!({
        "id": row.get::<_,String>(0)?,
        "workspace_id": row.get::<_,String>(1)?,
        "kind": row.get::<_,String>(2)?,
        "title": row.get::<_,String>(3)?,
        "content": row.get::<_,String>(4)?,
        "source": row.get::<_,String>(5)?,
        "tags": tags,
        "revision": row.get::<_,i64>(7)?,
        "created_at": row.get::<_,String>(8)?,
        "updated_at": row.get::<_,String>(9)?
    }))
}

pub fn get(db: &Connection, ws: &str, id: &str) -> Result<Value> {
    let mut statement = db.prepare(&format!("{LIVE} AND id=?"))?;
    let mut rows = statement.query([ws, id])?;
    record(rows.next()?.context("memory not found")?)
}
pub fn export(db: &Connection, ws: &str, format: &str) -> Result<()> {
    let mut statement = db.prepare(&format!("{LIVE} ORDER BY id"))?;
    let mut rows = statement.query([ws])?;
    let mut out = io::stdout().lock();
    while let Some(row) = rows.next()? {
        let m = record(row)?;
        match format {
            "markdown" => writeln!(
                out,
                "## {}\n\n{}\n\nSource: {}\n",
                m["title"].as_str().unwrap(),
                m["content"].as_str().unwrap(),
                m["source"].as_str().unwrap()
            )?,
            "v1" => writeln!(out, "{}", json!({"version":1,"memory":m}))?,
            _ => writeln!(out, "{m}")?,
        }
    }
    Ok(())
}

pub fn blocked(db: &Connection, ws: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM links WHERE workspace=? AND
          (blocked=1 OR needs_reset=1 OR generation IS NULL OR (lease_hours>0 AND (last_contact IS NULL OR last_contact>unixepoch()+60
            OR last_contact+lease_hours*3600<=unixepoch()))))",
        [ws],
        |r| r.get(0),
    )?)
}

pub fn check_access(db: &Connection, ws: &str) -> Result<()> {
    ensure!(
        !blocked(db, ws)?,
        "replica blocked; check status for reset, authorization or lease expiry"
    );
    Ok(())
}
