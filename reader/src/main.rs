//! Supervised read-only worker. No network listener, client token, or write API.
use anyhow::{Context, Result, ensure};
use kasane_context::Entry;
use postgres::{Client, Config, IsolationLevel, NoTls, config::Host};
use serde::Deserialize;
use serde_json::json;
use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    net::IpAddr,
    time::Duration,
};
use uuid::Uuid;

const SQL: &str = include_str!("../../internal/store/task.sql");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    id: u64,
    snapshot: String,
    workspace: String,
    task: String,
    budget: usize,
}

fn connect() -> Result<Client> {
    let dsn =
        fs::read_to_string(env::var_os("READER_DSN_FILE").context("missing credential file")?)?;
    let mut cfg: Config = dsn.trim().parse()?;
    // NoTls is permitted only on private IPC or a literal loopback address.
    ensure!(
        cfg.get_hostaddrs().is_empty()
            && cfg.get_hosts().len() == 1
            && match &cfg.get_hosts()[0] {
                Host::Tcp(host) => host.parse::<IpAddr>().is_ok_and(|addr| addr.is_loopback()),
                Host::Unix(path) => path.is_absolute(),
            },
        "use a local PostgreSQL endpoint"
    );
    cfg.connect_timeout(Duration::from_secs(1));
    let mut client = cfg.connect(NoTls)?;
    client.batch_execute("SET default_transaction_read_only=on; SET statement_timeout='150ms'; SET idle_in_transaction_session_timeout='1s'")?;
    let restricted:bool=client.query_one(
        "SELECT NOT (rolsuper OR rolcreaterole OR rolcreatedb OR rolreplication OR rolbypassrls)
           AND NOT has_table_privilege(current_user,'memories','SELECT,INSERT,UPDATE,DELETE')
           AND has_table_privilege(current_user,'kasane_reader_rows','SELECT')
           FROM pg_roles WHERE rolname=current_user",&[])?.try_get(0)?;
    ensure!(restricted, "reader needs a restricted login");
    Ok(client)
}

fn read(client: &mut Client, sql: &str, req: Request) -> Result<serde_json::Value> {
    ensure!(
        req.version == 1
            && req.task.len() <= 2048
            && (1..=40000).contains(&req.budget)
            && Uuid::parse_str(&req.workspace)?.to_string() == req.workspace,
        "invalid request"
    );
    // PostgreSQL's SET TRANSACTION SNAPSHOT takes a string literal, not a bind parameter.
    ensure!(
        !req.snapshot.is_empty()
            && req.snapshot.len() <= 64
            && req
                .snapshot
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'-'),
        "invalid snapshot"
    );
    let mut tx = client
        .build_transaction()
        .isolation_level(IsolationLevel::RepeatableRead)
        .read_only(true)
        .start()?;
    tx.batch_execute(&format!("SET TRANSACTION SNAPSHOT '{}'", req.snapshot))?;
    let mut notes = vec![];
    let mut profile = vec![];
    for row in tx.query(sql, &[&req.workspace, &req.task])? {
        ensure!(row.try_get::<_, &str>(2)? == req.workspace, "unscoped row");
        let item = Entry {
            id: row.try_get(1)?,
            title: row.try_get(3)?,
            content: row.try_get(4)?,
            source: row.try_get(5)?,
        };
        match row.try_get::<_, &str>(0)? {
            "memory" => notes.push(item),
            "practice" | "stack" => profile.push(item),
            _ => anyhow::bail!("invalid kind"),
        }
    }
    tx.commit()?;
    let result =
        kasane_context::pack(notes, profile, 0, req.budget).context("invalid candidates")?;
    Ok(json!({"version":1,"id":req.id,"workspace":req.workspace,"result":result}))
}

fn serve() -> Result<()> {
    let mut client = connect()?;
    let sql = SQL.replace("FROM memories ", "FROM kasane_reader_rows ");
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut line = String::new();
        let n = input.by_ref().take(16385).read_line(&mut line)?;
        if n == 0 {
            return Ok(());
        }
        ensure!(n <= 16384 && line.ends_with('\n'), "framing error");
        let result = read(&mut client, &sql, serde_json::from_str(&line)?)?;
        writeln!(output, "{result}")?;
        output.flush()?;
    }
}
fn main() {
    // Neither protocol nor database errors may log input or credential material.
    if serve().is_err() {
        std::process::exit(1)
    }
}
