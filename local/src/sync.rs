//! One explicitly linked local workspace per remote. No network inside a SQLite transaction.
use crate::{credentials, store};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{env, fs, os::unix::fs::OpenOptionsExt, path::Path, time::Duration};
use uuid::Uuid;

#[derive(clap::Args)]
pub struct Options {
    /// Public service origin, only for the initial link.
    #[arg(long, requires = "workspace")]
    origin: Option<String>,
    #[arg(long, requires = "origin")]
    workspace: Option<Uuid>,
    /// Allow upload of existing local records on first link.
    #[arg(long, requires = "origin")]
    include_existing: bool,
    /// Require renewed authorization after this many offline hours (0 disables).
    #[arg(long,conflicts_with="forget_key",value_parser=clap::value_parser!(u32).range(0..=720))]
    lease_hours: Option<u32>,
    /// Download only. Never submit, cancel or settle uploads.
    #[arg(long)]
    pull_only: bool,
    /// Save the verified environment key in OS credential storage.
    #[arg(long, conflicts_with = "keychain")]
    save_key: bool,
    /// Use the key saved for this exact link.
    #[arg(long, conflicts_with = "origin")]
    keychain: bool,
    /// Authenticate and export pending live drafts without relinking or syncing.
    #[arg(long, conflicts_with_all=["origin","keychain","save_key","watch","take_remote","pull_only","forget_key","lease_hours"])]
    recover_drafts: bool,
    /// Remove the saved key without contacting the server.
    #[arg(long, conflicts_with_all=["origin","keychain","save_key","watch","take_remote","pull_only"])]
    forget_key: bool,
    /// Poll until the process is stopped. Authentication and conflicts stop polling.
    #[arg(long)]
    watch: bool,
    /// Resolve one conflict by accepting the server version.
    #[arg(long, requires = "expected_revision", conflicts_with = "watch")]
    take_remote: Option<Uuid>,
    #[arg(long, requires = "take_remote")]
    expected_revision: Option<i64>,
}
#[derive(Debug)]
struct ResetRequired;
impl std::fmt::Display for ResetRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "server generation changed; use sync --recover-drafts and bootstrap in a new home",
        )
    }
}
impl std::error::Error for ResetRequired {}

struct Remote {
    endpoint: String,
    generation: String,
    token: String,
    owner: String,
    workspace: String,
    client: ureq::Agent,
}
#[derive(Deserialize)]
struct Reply {
    generation: String,
    protocol: u8,
    writable: bool,
    owner: String,
    workspace: String,
    revision: Option<i64>,
    events: Option<Vec<Event>>,
}
#[derive(Deserialize)]
struct Event {
    id: String,
    cursor: i64,
    revision: i64,
    removed: bool,
    memory: Option<store::Fields>,
}

impl Remote {
    fn new(origin: &str, workspace: String, owner: String) -> Result<Self> {
        let url = url::Url::parse(origin)?;
        ensure!(
            url.origin().ascii_serialization() == origin
                && (url.scheme() == "https"
                    || url.scheme() == "http"
                        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))),
            "use a canonical HTTPS origin without a trailing slash (HTTP only on loopback)"
        );
        let client = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(12)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Self {
            generation: String::new(),
            token: String::new(),
            endpoint: format!("{origin}/api/v1/sync/{workspace}"),
            owner,
            workspace,
            client,
        })
    }
    // A read key can still authorize local export when a write was refused.
    // Probe with the pinned identity and fail closed if the probe fails.
    fn hello(&self) -> Result<Reply> {
        self.request(json!({"owner":self.owner,"hello":true}))
    }
    fn write(&self, body: Value) -> Result<Reply> {
        match self.request(body) {
            Err(e) if denied(&e) && self.hello().is_ok() => {
                bail!("upload refused ({e}); pending changes need a write key")
            }
            result => result,
        }
    }
    fn request(&self, mut body: Value) -> Result<Reply> {
        body["protocol"] = json!(2);
        body["generation"] = json!(self.generation);
        let token = &self.token;
        ensure!(!token.is_empty(), "empty sync key");
        let mut retries = 0;
        let mut resp = loop {
            let attempt = self
                .client
                .post(&self.endpoint)
                .header("Authorization", format!("Bearer {token}"))
                .send_json(&body);
            let retry = match &attempt {
                Ok(resp) => matches!(resp.status().as_u16(), 429 | 502 | 504),
                Err(ureq::Error::Timeout(_) | ureq::Error::Io(_)) => true,
                _ => false,
            };
            if !retry || retries == 3 {
                break attempt?;
            }
            let jitter = Uuid::new_v4().as_bytes()[0] as u64;
            std::thread::sleep(Duration::from_millis((200 << retries) + jitter));
            retries += 1;
        };
        if matches!(resp.status().as_u16(), 401 | 403) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("sync refused (HTTP {})", resp.status()),
            )
            .into());
        }
        ensure!(resp.status() != 412, ResetRequired);
        ensure!(
            resp.status() == 200,
            "sync refused (HTTP {})",
            resp.status()
        );
        let reply: Reply = resp
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_json()?;
        ensure!(
            reply.workspace == self.workspace
                && !reply.owner.is_empty()
                && (self.owner.is_empty() || reply.owner == self.owner),
            "remote identity changed"
        );
        ensure!(
            reply.protocol == 2 && Uuid::parse_str(&reply.generation).is_ok(),
            "incompatible sync server"
        );
        ensure!(
            self.generation.is_empty() || self.generation == reply.generation,
            ResetRequired
        );
        Ok(reply)
    }
}

const DIRTY: &str = " FROM memories m LEFT JOIN replicas r ON r.memory=m.id WHERE m.workspace=? AND
 ((r.memory IS NULL AND m.deleted=0) OR (r.memory IS NOT NULL AND m.revision<>r.acknowledged))";

pub fn status(db: &Connection, ws: &str) -> Result<Value> {
    let link=db.query_row("SELECT origin,remote,owner,cursor,last_ok,blocked,generation,last_pull,last_contact,writable,conflict,EXISTS(SELECT 1 FROM sending WHERE sending.workspace=links.workspace),lease_hours,(needs_reset=1 OR generation IS NULL) FROM links WHERE workspace=?",[ws],|r|Ok(json!({
        "origin":r.get::<_,String>(0)?,"workspace":r.get::<_,String>(1)?,"owner":r.get::<_,String>(2)?,
        "cursor":r.get::<_,i64>(3)?,"last_success":r.get::<_,Option<i64>>(4)?,"blocked":r.get::<_,bool>(5)?,
        "generation":r.get::<_,Option<String>>(6)?,"last_pull":r.get::<_,Option<i64>>(7)?,
        "last_contact":r.get::<_,Option<i64>>(8)?,"write_grant":r.get::<_,Option<bool>>(9)?,
        "conflict":r.get::<_,Option<String>>(10)?.and_then(|s|serde_json::from_str::<Value>(&s).ok()),
        "awaiting_receipt":r.get::<_,bool>(11)?,"lease_hours":r.get::<_,i64>(12)?,"needs_reset":r.get::<_,bool>(13)?
    }))).optional()?;
    let Some(mut link) = link else {
        return Ok(Value::Null);
    };
    link["access_blocked"] = json!(store::blocked(db, ws)?);
    if link["access_blocked"] == true {
        link["conflict"] = Value::Null;
    }
    link["pending"] = json!(db.query_row(&format!("SELECT count(*){DIRTY}"), [ws], |r| {
        r.get::<_, i64>(0)
    })?);
    Ok(link)
}

fn connect(db: &mut Connection, ws: &str, options: &Options) -> Result<Remote> {
    let link: Option<(String, String, String, Option<String>)> = db
        .query_row(
            "SELECT origin,remote,owner,generation FROM links WHERE workspace=?",
            [ws],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    if let Some((origin, remote, owner, generation)) = link {
        ensure!(
            options.origin.is_none(),
            "already linked; run sync without an origin"
        );
        let mut r = Remote::new(&origin, remote, owner)?;
        if options.recover_drafts {
            ensure!(
                !r.owner.is_empty() && Uuid::parse_str(&r.workspace).is_ok(),
                "invalid pinned identity"
            );
            return Ok(r);
        }
        r.generation =
            generation.context("legacy sync link; export drafts and bootstrap in a new home")?;
        ensure!(Uuid::parse_str(&r.generation).is_ok(), "invalid generation");
        return Ok(r);
    }
    let origin = options
        .origin
        .as_ref()
        .context("first sync requires --origin and --workspace")?;
    let mut remote = Remote::new(
        origin,
        options.workspace.context("missing workspace")?.to_string(),
        String::new(),
    )?;
    remote.token = env::var("KASANE_MCP_TOKEN").context("set KASANE_MCP_TOKEN for sync")?;
    let reply = remote.hello()?;
    remote.generation = reply.generation;
    remote.owner = reply.owner;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM memories WHERE workspace=? AND deleted=0",
        [ws],
        |r| r.get(0),
    )?;
    ensure!(
        count == 0 || options.include_existing,
        "{count} existing records; review export before linking with --include-existing"
    );
    tx.execute(
        "INSERT INTO links(workspace,origin,remote,owner,generation) VALUES(?,?,?,?,?)",
        params![
            ws,
            origin,
            remote.workspace,
            remote.owner,
            remote.generation
        ],
    )?;
    tx.commit()?;
    Ok(remote)
}

fn pull(db: &mut Connection, ws: &str, remote: &Remote, options: &Options) -> Result<usize> {
    let mut count = 0;
    let mut resolve = options.take_remote;
    loop {
        let after: i64 = db.query_row("SELECT cursor FROM links WHERE workspace=?", [ws], |r| {
            r.get(0)
        })?;
        let page = remote
            .request(json!({"owner":remote.owner,"after":after}))?
            .events
            .context("missing events")?;
        if page.is_empty() {
            db.execute(
                "UPDATE links SET last_pull=unixepoch(),conflict=NULL WHERE workspace=?",
                [ws],
            )?;
            ensure!(resolve.is_none(), "no conflicting change for this ID");
            break;
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut cursor = after;
        let mut stop = None;
        for change in page {
            ensure!(
                change.cursor > cursor
                    && change.revision > 0
                    && change.removed == change.memory.is_none(),
                "invalid event"
            );
            let prior = cursor;
            cursor = change.cursor;
            let rid = Uuid::parse_str(&change.id)?.to_string();
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sending WHERE workspace=? AND remote_id=?)",
                params![ws, rid],
                |r| r.get::<_, bool>(0),
            )? {
                cursor = prior;
                stop = Some(
                    "unconfirmed delivery for this record; run sync with a write key to settle"
                        .into(),
                );
                break;
            }
            let mapping:Option<(String,i64,i64,i64)>=tx.query_row(
                "SELECT m.id,r.base,r.acknowledged,m.revision FROM replicas r JOIN memories m ON m.id=r.memory
                 WHERE r.workspace=? AND r.remote_id=? AND m.workspace=r.workspace",params![ws,rid],
                |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
            if mapping.is_none() && change.removed {
                continue;
            }
            let (id, base, ack, rev) =
                mapping.unwrap_or_else(|| (Uuid::new_v4().to_string(), 0, 0, 0));
            if base >= change.revision {
                continue;
            }
            if ack != rev {
                if resolve.map(|v| v.to_string()).as_deref() != Some(&id)
                    || options.expected_revision != Some(rev)
                {
                    tx.execute("UPDATE links SET conflict=? WHERE workspace=?",params![json!({"id":id,"local_revision":rev,"remote_revision":change.revision,"removed":change.removed}).to_string(),ws])?;
                    cursor = prior;
                    stop = Some(format!(
                        "conflict on {id} at local revision {rev}; export before resolving with --take-remote {id} --expected-revision {rev}"
                    ));
                    break;
                }
                tx.execute(
                    "DELETE FROM sending WHERE workspace=? AND memory=?",
                    params![ws, id],
                )?;
                tx.execute("UPDATE links SET conflict=NULL WHERE workspace=?", [ws])?;
                resolve = None;
            }
            if let Some(f) = change.memory {
                let f = f.normalize()?;
                ensure!(
                    matches!(f.kind.as_str(), "memory" | "stack" | "practice"),
                    "invalid kind"
                );
                tx.execute("INSERT INTO memories(id,workspace,kind,title,content,source,tags) VALUES(?,?,?,?,?,?,?)
                    ON CONFLICT(id) DO UPDATE SET kind=excluded.kind,title=excluded.title,content=excluded.content,
                    source=excluded.source,tags=excluded.tags,revision=memories.revision+1,deleted=0,updated_at=excluded.updated_at
                    WHERE memories.workspace=excluded.workspace",
                    params![id,ws,f.kind,f.title,f.content,f.source,serde_json::to_string(&f.tags)?])?;
            } else {
                tx.execute("UPDATE memories SET deleted=1,title='',source='',content='',tags='[]',revision=revision+1 WHERE workspace=? AND id=?",params![ws,id])?;
            }
            tx.execute("INSERT INTO replicas VALUES (?,?,?,?,?) ON CONFLICT(memory) DO UPDATE SET base=excluded.base,acknowledged=excluded.acknowledged",params![id,ws,rid,change.revision,rev+1])?;
            count += 1;
        }
        ensure!(
            tx.execute(
                "UPDATE links SET cursor=? WHERE workspace=? AND cursor=?",
                params![cursor, ws, after]
            )? == 1,
            "concurrent sync"
        );
        tx.commit()?;
        if let Some(reason) = stop {
            bail!("{reason}")
        }
    }
    Ok(count)
}

fn push(db: &mut Connection, ws: &str, remote: &Remote) -> Result<usize> {
    let mut count = 0;
    loop {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let next: Option<(String, i64, bool)> = tx
            .query_row(
                &format!("SELECT m.id,m.revision,m.deleted{DIRTY} ORDER BY m.rowid LIMIT 1"),
                [ws],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((id, revision, deleted)) = next else {
            break;
        };
        tx.execute(
            "INSERT INTO replicas VALUES(?,?,?,0,0) ON CONFLICT(memory) DO NOTHING",
            params![id, ws, Uuid::new_v4().to_string()],
        )?;
        let (rid, base): (String, i64) = tx.query_row(
            "SELECT remote_id,base FROM replicas WHERE memory=? AND workspace=?",
            params![id, ws],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // Stable across retries and offline edits. Receipts never carry the body.
        let op = tx
            .query_row(
                "SELECT operation FROM sending WHERE workspace=? AND memory=? AND revision=?",
                params![ws, id, revision],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        tx.execute(
            "INSERT OR REPLACE INTO sending VALUES(?,?,?,?,?)",
            params![ws, id, revision, op, rid],
        )?;
        let mut mutation = json!({"operation":op,"id":rid,"base":base,"delete":deleted});
        if !deleted {
            let fields: store::Fields = serde_json::from_value(store::get(&tx, ws, &id)?)?;
            mutation["fields"] = json!(fields);
        }
        tx.commit()?;
        let reply = remote
            .write(json!({"owner":remote.owner,"push":mutation}))
            .with_context(|| format!("push stopped for {id} at revision {revision}"))?;
        ensure!(reply.revision == Some(base + 1), "unexpected push revision");
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            tx.execute(
                "DELETE FROM sending WHERE workspace=? AND operation=?",
                params![ws, op]
            )? == 1,
            "concurrent sync"
        );
        ensure!(
            tx.execute(
                "UPDATE replicas SET base=?,acknowledged=? WHERE memory=? AND base=?",
                params![base + 1, revision, id, base]
            )? == 1,
            "concurrent mutation"
        );
        tx.commit()?;
        count += 1;
    }
    Ok(count)
}

fn denied(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|io| io.kind() == std::io::ErrorKind::PermissionDenied)
}

pub fn run(db: &mut Connection, ws: &str, opts: Options) -> Result<()> {
    let path =
        Path::new(db.path().context("missing database")?).with_file_name(format!("{ws}.lock"));
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    lock.try_lock().context("another sync client is running")?;
    if !opts.recover_drafts
        && !opts.forget_key
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM links WHERE workspace=? AND needs_reset=1)",
            [ws],
            |r| r.get::<_, bool>(0),
        )?
    {
        bail!(ResetRequired)
    }
    let result = exchange(db, ws, opts);
    if let Err(e) = &result
        && e.is::<ResetRequired>()
    {
        db.execute("UPDATE links SET needs_reset=1 WHERE workspace=?", [ws])?;
    }
    if let Err(e) = &result
        && denied(e)
    {
        db.execute("UPDATE links SET blocked=1 WHERE workspace=?", [ws])?;
    }
    result
}

fn exchange(db: &mut Connection, ws: &str, opts: Options) -> Result<()> {
    let mut remote = connect(db, ws, &opts)?;
    if opts.recover_drafts {
        // A legacy/restored device may have lost its lease. Reauthorize the
        // exact pinned owner and workspace for this export only. Keep the link
        // fenced and never use this operation to read clean replicated rows.
        remote.token = env::var("KASANE_MCP_TOKEN").context("set KASANE_MCP_TOKEN for recovery")?;
        remote.hello()?;
        let tx = db.transaction()?;
        let mut stmt = tx.prepare(&format!("SELECT m.id{DIRTY} AND m.deleted=0 ORDER BY m.id"))?;
        let mut ids = stmt.query([ws])?;
        use std::io::Write;
        let mut output = std::io::stdout().lock();
        while let Some(row) = ids.next()? {
            let id: String = row.get(0)?;
            let record = store::get(&tx, ws, &id)?;
            writeln!(output, "{}", json!({"version":1,"memory":record}))?;
        }
        return Ok(());
    }
    let account = credentials::account(&remote.endpoint, &remote.owner, &remote.generation, ws);
    if opts.forget_key {
        credentials::native::remove(&account)?;
        println!("{}", json!({"removed":true}));
        return Ok(());
    }
    let mut save = opts.save_key;
    loop {
        remote.token = if opts.keychain {
            credentials::native::get(&account)?
        } else {
            env::var("KASANE_MCP_TOKEN").context("set KASANE_MCP_TOKEN for sync")?
        };
        let grant = remote.hello()?;
        db.execute(
            "UPDATE links SET blocked=0,last_contact=unixepoch(),writable=?,lease_hours=COALESCE(?,lease_hours) WHERE workspace=?",
            params![grant.writable,opts.lease_hours, ws],
        )?;
        if save {
            credentials::native::set(&account, &remote.token)?;
            save = false;
        }
        let writing = grant.writable && !opts.pull_only;
        // Recover lost acknowledgements without replaying an obsolete body.
        let pending: Option<(String, i64, String)> = db
            .query_row(
                "SELECT memory,revision,operation FROM sending WHERE workspace=?",
                [ws],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((id, revision, op)) = pending {
            let receipt = if writing {
                Some(
                    remote
                        .write(json!({"owner":remote.owner,"settle":op}))?
                        .revision
                        .context("missing receipt")?,
                )
            } else {
                remote
                    .request(json!({"owner":remote.owner,"receipt":op}))?
                    .revision
            };
            // Absence is ambiguous until write-authorized settlement. Keep the
            // operation, pull preceding unrelated changes, and fence its ID.
            if let Some(confirmed) = receipt {
                ensure!(confirmed >= 0, "invalid receipt");
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if confirmed > 0 {
                    ensure!(tx.execute("UPDATE replicas SET base=?,acknowledged=? WHERE memory=? AND workspace=? AND base=?",
                    params![confirmed,revision,id,ws,confirmed-1])?==1,"concurrent receipt");
                    tx.execute(
                        "DELETE FROM sending WHERE workspace=? AND operation=?",
                        params![ws, op],
                    )?;
                } else {
                    // Never submit a delete at base zero if no create was committed.
                    tx.execute("DELETE FROM replicas WHERE memory=? AND base=0 AND EXISTS (SELECT 1 FROM memories WHERE id=? AND deleted=1)",params![id,id])?;
                    tx.execute(
                        "DELETE FROM sending WHERE workspace=? AND operation=?",
                        params![ws, op],
                    )?;
                }
                tx.commit()?;
            }
        }
        let received = pull(db, ws, &remote, &opts)?;
        let sent = if writing { push(db, ws, &remote)? } else { 0 };
        let pending = status(db, ws)?["pending"] != 0;
        ensure!(
            writing || opts.pull_only || !pending,
            "pull complete; pending uploads need a write key or use --pull-only"
        );
        db.execute(
            "UPDATE links SET last_ok=CASE WHEN ? THEN last_ok ELSE unixepoch() END WHERE workspace=?",
            params![pending,ws],
        )?;
        println!(
            "{}",
            json!({"received":received,"sent":sent,"sync":status(db,ws)?})
        );
        if !opts.watch {
            break;
        }
        std::thread::sleep(Duration::from_secs(60));
    }
    Ok(())
}
