//! Single-workspace local reader. One bounded response, invalidated on any SQLite commit.
use crate::{store, workflow};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    time::Duration,
};

fn socket(db: &Connection, ws: &str) -> Result<PathBuf> {
    let dir = Path::new(db.path().context("missing database")?)
        .parent()
        .context("missing parent")?;
    Ok(dir.join(format!("{ws}.sock")))
}
struct Cached {
    version: i64,
    input: Value,
    output: Value,
}
fn request(
    stream: &mut UnixStream,
    db: &mut Connection,
    root: &Path,
    ws: &str,
    cache: &mut Option<Cached>,
) -> Result<()> {
    let limit = Some(Duration::from_millis(250));
    stream.set_read_timeout(limit)?;
    stream.set_write_timeout(limit)?;
    let mut raw = String::new();
    BufReader::new(stream.take(16385)).read_line(&mut raw)?;
    ensure!(raw.len() <= 16384, "oversize request");
    let input: Value = serde_json::from_str(&raw)?;
    let budget = input["budget"].as_u64().context("invalid budget")?;
    ensure!(
        input["version"] == 1 && (1..=40000).contains(&budget),
        "invalid request"
    );
    let tx = db.transaction()?;
    ensure!(store::resolve(&tx, root, None)? == ws, "binding changed");
    store::check_access(&tx, ws)?;
    let version: i64 = tx.query_row("PRAGMA data_version", [], |row| row.get(0))?;
    if let Some(c) = cache.as_ref()
        && c.version == version
        && c.input == input
    {
        tx.commit()?;
        writeln!(stream, "{}", c.output)?;
        return Ok(());
    }
    let out = workflow::brief(
        &tx,
        ws,
        input["task"].as_str().context("missing task")?,
        budget as usize,
    )?;
    let expiring: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM handoffs WHERE workspace=?1)
           OR EXISTS(SELECT 1 FROM defaults d JOIN links l ON l.workspace=d.personal WHERE d.workspace=?1 AND l.lease_hours>0)",
        [ws],
        |r| r.get(0),
    )?;
    tx.commit()?;
    writeln!(stream, "{out}")?;
    *cache = if expiring {
        None
    } else {
        Some(Cached {
            version,
            input,
            output: out,
        })
    };
    Ok(())
}
pub fn run(db: &mut Connection, root: &Path, ws: &str) -> Result<()> {
    let path = socket(db, ws)?;
    if let Ok(m) = path.symlink_metadata() {
        use std::os::unix::fs::FileTypeExt;
        ensure!(
            m.file_type().is_socket()
                && matches!(UnixStream::connect(&path),Err(ref e) if e.kind()==std::io::ErrorKind::ConnectionRefused),
            "socket in use"
        );
        fs::remove_file(&path)?;
    }
    let server = UnixListener::bind(path)?;
    let mut cache = None;
    for conn in server.incoming() {
        let mut stream = conn?;
        let _ = request(&mut stream, db, root, ws, &mut cache);
    }
    Ok(())
}
pub fn read(db: &Connection, ws: &str, task: &str, budget: usize) -> Result<Value> {
    let mut stream = UnixStream::connect(socket(db, ws)?)?;
    let limit = Some(Duration::from_millis(300));
    stream.set_read_timeout(limit)?;
    stream.set_write_timeout(limit)?;
    writeln!(
        stream,
        "{}",
        json!({"version":1,"task":task,"budget":budget})
    )?;
    let reply: Value = serde_json::from_reader(stream.take(524288))?;
    ensure!(reply["workspace_id"] == ws, "workspace mismatch");
    Ok(reply)
}
