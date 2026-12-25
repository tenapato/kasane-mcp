//! Local-first Unix client. Only explicit sync commands use the network.
mod agent;
mod context;
mod credentials;
mod daemon;
mod hooks;
mod store;
mod sync;
mod trial;
mod workflow;
use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use rusqlite::TransactionBehavior;
use serde_json::json;
use std::io::{self, Read, Seek, Write};
use uuid::Uuid;

#[derive(Parser)]
#[command(version, about = "Local project memory for a Git worktree")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(hide = true)]
    ShadowPack,
    /// Serve context over a private Unix socket for this workspace.
    Daemon,
    /// SessionStart handler. Emits no notes on error.
    Hook,
    /// Preview, install or remove a project startup hook.
    Hooks {
        #[arg(value_parser=["codex","claude","gemini"])]
        client: String,
        #[arg(long)]
        apply: bool,
        #[arg(long)]
        remove: bool,
    },
    /// Bind this worktree to a new workspace, or explicitly share a local one.
    Init {
        #[arg(long)]
        workspace: Option<Uuid>,
    },
    /// Exchange changes with a linked server using KASANE_MCP_TOKEN.
    Sync(sync::Options),
    /// Show the local workspace ID and live memory count.
    Status,
    /// Create a memory, or replace all its fields with --id and --expected-revision.
    Remember {
        #[arg(long, requires = "expected_revision", conflicts_with = "key")]
        id: Option<Uuid>,
        #[arg(long, requires = "id")]
        expected_revision: Option<i64>,
        #[arg(long)]
        key: Option<String>,
        #[arg(long)]
        title: String,
        /// Exact text, or - to read UTF-8 from stdin.
        content: String,
        #[arg(long, default_value = "memory", value_parser = ["memory","stack","practice"])]
        kind: String,
        #[arg(long, default_value = "")]
        source: String,
        #[arg(long = "tag")]
        tags: Vec<String>,
    },
    /// Return exact current fields and revision.
    Get {
        id: Uuid,
    },
    /// Remove a memory from live retrieval and clear its authored fields.
    Forget {
        id: Uuid,
        #[arg(long)]
        expected_revision: i64,
    },
    /// Pack task matches and the project profile as sourced, budgeted JSON.
    #[command(visible_aliases = ["start","ask"])]
    Context {
        #[arg(long, default_value = "")]
        task: String,
        #[arg(long = "path")]
        paths: Vec<String>,
        #[arg(long)]
        resident: bool,
        #[arg(long, default_value_t = 12000, value_parser = clap::value_parser!(u32).range(0..=40000))]
        budget: u32,
    },
    /// Preview a tracked project file. Supply the printed digest to approve.
    Import {
        file: String,
        #[arg(long)]
        apply: Option<String>,
    },
    /// Check approved source files for changes in this checkout.
    Sources,
    /// Record one observed session in the local evaluation.
    Rate(trial::Record),
    /// Print aggregate results of the voluntary local evaluation.
    Trial,
    /// Preview or approve an expiring local handoff.
    Finish {
        note: String,
        #[arg(long)]
        evidence: Option<String>,
        #[arg(long)]
        next: Option<String>,
        #[arg(long)]
        blocker: Option<String>,
        #[arg(long = "path")]
        paths: Vec<String>,
        #[arg(long,default_value_t=24,value_parser=clap::value_parser!(u32).range(1..=168))]
        hours: u32,
        #[arg(long)]
        approve: bool,
    },
    /// Print a project-specific configuration snippet without editing client settings.
    Integrations {
        #[arg(value_parser=["codex","claude","gemini","cursor","markdown"])]
        client: String,
    },
    /// Read-only local server over stdin and stdout.
    #[command(visible_alias = "serve")]
    Mcp {
        #[arg(long)]
        repo: Option<std::path::PathBuf>,
    },
    History {
        id: Uuid,
    },
    Undo {
        id: Uuid,
        revision: i64,
        #[arg(long)]
        expected_revision: i64,
    },
    /// Add a local personal profile to this project or clear it with no argument.
    Defaults {
        workspace: Option<Uuid>,
    },
    /// Review duplicate titles, repeated content, old notes and archived entries.
    Review,
    /// Hide a record from local task context only. Server data and exports are unchanged.
    Archive {
        id: Uuid,
        #[arg(long)]
        expected_revision: i64,
        #[arg(long)]
        restore: bool,
    },
    /// Explicitly allow or remove access to another local project for lookup.
    Allow {
        workspace: Uuid,
        #[arg(long)]
        remove: bool,
    },
    /// Explicit lookup in an allowed project. Never inherits other defaults.
    Lookup {
        workspace: Uuid,
        task: String,
    },
    /// Restore a JSONL export from stdin as new records.
    Restore,
    /// Rebuild the local full-text index from live records.
    Repair,
    /// Write all live records as JSON lines to stdout.
    Export {
        #[arg(long,value_parser=["jsonl","markdown","v1"],default_value="jsonl")]
        format: String,
    },
}

fn main() -> Result<()> {
    let mut command = Cli::parse().command;
    if matches!(command, Command::ShadowPack) {
        return context::shadow();
    }
    if matches!(command, Command::Hook) {
        if hooks::startup().is_err() {
            eprintln!("Kasane startup context unavailable");
            println!("{{}}");
        }
        return Ok(());
    }
    // Never hold a database lock while waiting for input.
    if let Command::Remember { content, .. } = &mut command
        && content == "-"
    {
        content.clear();
        io::stdin().take(65537).read_to_string(content)?;
    }
    let restore = if matches!(command, Command::Restore) {
        let mut staged = tempfile::tempfile()?;
        io::copy(&mut io::stdin().lock(), &mut staged)?;
        staged.rewind()?;
        Some(io::BufReader::new(staged))
    } else {
        None
    };
    if let Command::Mcp { repo: Some(dir) } = &command {
        ensure!(dir.is_absolute(), "absolute repo path required");
        std::env::set_current_dir(dir)?;
        ensure!(
            store::worktree()? == dir.canonicalize()?,
            "expected bound repository root"
        );
    }
    let root = store::worktree()?;
    let init = matches!(command, Command::Init { .. });
    let mut db = store::open(&root, init)?;
    if matches!(command, Command::Mcp { .. }) {
        return agent::serve(&mut db, &root);
    }
    let behavior = match command {
        Command::Allow { .. }
        | Command::Archive { .. }
        | Command::Rate(_)
        | Command::Import { apply: Some(_), .. }
        | Command::Restore
        | Command::Repair
        | Command::Undo { .. }
        | Command::Defaults { .. }
        | Command::Finish { approve: true, .. }
        | Command::Init { .. }
        | Command::Remember { .. }
        | Command::Forget { .. } => TransactionBehavior::Immediate,
        _ => TransactionBehavior::Deferred,
    };
    let tx = db.transaction_with_behavior(behavior)?;
    let requested = match &command {
        Command::Init { workspace } => Some(workspace.map(|id| id.to_string())),
        _ => None,
    };
    let ws = store::resolve(&tx, &root, requested)?;
    if !matches!(
        command,
        Command::Status | Command::Sync(_) | Command::Hooks { remove: true, .. }
    ) {
        store::check_access(&tx, &ws)?;
    }
    let output = match command {
        Command::Hook | Command::ShadowPack => unreachable!(),
        Command::Hooks {
            client,
            apply,
            remove,
        } => hooks::configure(&tx, &root, &client, apply, remove)?,
        Command::Daemon => {
            tx.commit()?;
            return daemon::run(&mut db, &root, &ws);
        }
        Command::Sync(opts) => {
            tx.commit()?;
            return sync::run(&mut db, &ws, opts);
        }
        Command::Init { .. } | Command::Status => {
            let count: i64 = tx.query_row(
                "SELECT count(*) FROM memories WHERE workspace=? AND deleted=0",
                [&ws],
                |r| r.get(0),
            )?;
            json!({"workspace_id":ws,"memory_count":count,"sync":sync::status(&tx,&ws)?})
        }
        Command::Remember {
            id,
            expected_revision,
            key,
            title,
            content,
            source,
            tags,
            kind,
        } => {
            let input = store::Fields {
                title,
                content,
                source,
                tags,
                kind,
            }
            .normalize()?;
            let id = store::remember(&tx, &ws, input, id, expected_revision, key)?;
            store::get(&tx, &ws, &id)?
        }
        Command::Get { id } => store::get(&tx, &ws, &id.to_string())?,
        Command::Forget {
            id,
            expected_revision,
        } => {
            let n = tx.execute(
                "UPDATE memories SET deleted=1,title='',content='',source='',tags='[]',
                 revision=revision+1,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
                 WHERE workspace=? AND id=? AND revision=? AND deleted=0",
                rusqlite::params![ws, id.to_string(), expected_revision],
            )?;
            ensure!(n == 1, "memory missing or revision conflict");
            json!({"ok":true})
        }
        Command::Mcp { .. } => unreachable!(),
        Command::Integrations { client } => return agent::config(&client, &root),
        Command::Import { file, apply } => workflow::import(&tx, &ws, &root, &file, apply)?,
        Command::History { id } => workflow::history(&tx, &ws, id)?,
        Command::Undo {
            id,
            revision,
            expected_revision,
        } => workflow::undo(&tx, &ws, id, revision, expected_revision)?,
        Command::Sources => workflow::sources(&tx, &ws, &root)?,
        Command::Rate(record) => trial::record(&tx, &ws, record)?,
        Command::Trial => trial::report(&tx, &ws)?,
        Command::Finish {
            mut note,
            evidence,
            next,
            blocker,
            paths,
            hours,
            approve,
        } => {
            ensure!(
                !note.trim().is_empty() && note.len() <= 4096,
                "expected handoff of 1–4096 bytes"
            );
            for (label, value) in [
                ("Files", (!paths.is_empty()).then(|| paths.join(", "))),
                ("Evidence", evidence),
                ("Blocker", blocker),
                ("Next", next),
            ] {
                if let Some(value) = value {
                    ensure!(!value.trim().is_empty(), "empty handoff field");
                    note.push_str(&format!("\n{label}: {value}"));
                }
            }
            ensure!(note.len() <= 4096, "handoff exceeds 4096 bytes");
            if approve {
                tx.execute(
                    "INSERT OR REPLACE INTO handoffs VALUES(?,?,unixepoch()+?)",
                    rusqlite::params![ws, note, hours * 3600],
                )?;
            }
            json!({"saved":approve,"hours":hours,"handoff":note})
        }
        Command::Defaults { workspace } => {
            tx.execute("DELETE FROM defaults WHERE workspace=?", [&ws])?;
            if let Some(id) = workspace {
                tx.execute(
                    "INSERT INTO defaults VALUES (?,?)",
                    rusqlite::params![ws, id.to_string()],
                )?;
            }
            json!({"personal":workspace.map(|v|v.to_string())})
        }
        Command::Review => workflow::review(&tx, &ws)?,
        Command::Archive {
            id,
            expected_revision,
            restore,
        } => {
            let row = store::get(&tx, &ws, &id.to_string())?;
            ensure!(row["revision"] == expected_revision, "stale revision");
            let sql = if restore {
                "DELETE FROM archived WHERE memory=?"
            } else {
                "INSERT OR IGNORE INTO archived VALUES (?)"
            };
            tx.execute(sql, [id.to_string()])?;
            json!({"archived":!restore})
        }
        Command::Allow { workspace, remove } => {
            let sql = if remove {
                "DELETE FROM allowed_sources WHERE workspace=? AND source=?"
            } else {
                "INSERT OR IGNORE INTO allowed_sources VALUES (?,?)"
            };
            ensure!(workspace.to_string() != ws, "use context for this project");
            tx.execute(sql, rusqlite::params![ws, workspace.to_string()])?;
            json!({"allowed":!remove,"source":workspace.to_string()})
        }
        Command::Lookup { workspace, task } => {
            let source = workspace.to_string();
            let allowed: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM allowed_sources WHERE workspace=? AND source=?)",
                rusqlite::params![ws, source],
                |r| r.get(0),
            )?;
            ensure!(allowed, "project is not on the allowlist");
            context::read(&tx, &source, &task, 12000)?
        }
        Command::Restore => workflow::restore(&tx, &ws, restore.expect("staged input"))?,
        Command::Repair => {
            tx.execute_batch("DELETE FROM search; INSERT INTO search(rowid,title,content,tags)
                SELECT rowid,title,content,(SELECT group_concat(value,' ') FROM json_each(tags))
                FROM memories WHERE deleted=0; INSERT INTO search(search) VALUES('integrity-check');")?;
            json!({"index":"rebuilt"})
        }
        Command::Context {
            task,
            paths,
            budget,
            resident,
        } => {
            let query = workflow::task_query(&task, &paths)?;
            let task = query.trim();
            let budget = if budget == 0 { 12000 } else { budget as usize };
            if resident {
                daemon::read(&tx, &ws, task, budget)
                    .or_else(|_| workflow::brief(&tx, &ws, task, budget))?
            } else {
                workflow::brief(&tx, &ws, task, budget)?
            }
        }
        Command::Export { format } => {
            store::export(&tx, &ws, &format)?;
            return Ok(());
        }
    };
    tx.commit()?;
    writeln!(io::stdout().lock(), "{output}")?;
    Ok(())
}
