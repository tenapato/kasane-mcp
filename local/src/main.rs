//! Offline Unix client. No network or repository-controlled configuration.
mod context;
mod store;
use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use rusqlite::TransactionBehavior;
use serde_json::json;
use std::io::{self, Read, Write};
use uuid::Uuid;

#[derive(Parser)]
#[command(version, about = "Local project memory for a Git worktree")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Bind this worktree to a new workspace, or explicitly share a local one.
    Init {
        #[arg(long)]
        workspace: Option<Uuid>,
    },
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
    Get { id: Uuid },
    /// Remove a memory from live retrieval and clear its authored fields.
    Forget {
        id: Uuid,
        #[arg(long)]
        expected_revision: i64,
    },
    /// Pack task matches and the project profile as sourced, budgeted JSON.
    #[command(visible_alias = "start")]
    Context {
        #[arg(long, default_value = "")]
        task: String,
        #[arg(long, default_value_t = 12000, value_parser = clap::value_parser!(u32).range(0..=40000))]
        budget: u32,
    },
    /// Write all live records as JSON lines to stdout.
    Export,
}

fn main() -> Result<()> {
    let mut command = Cli::parse().command;
    // Never hold a database lock while waiting for input.
    if let Command::Remember { content, .. } = &mut command
        && content == "-"
    {
        content.clear();
        io::stdin().take(65537).read_to_string(content)?;
    }
    let root = store::worktree()?;
    let init = matches!(command, Command::Init { .. });
    let mut db = store::open(&root, init)?;
    let behavior = match command {
        Command::Init { .. } | Command::Remember { .. } | Command::Forget { .. } => {
            TransactionBehavior::Immediate
        }
        _ => TransactionBehavior::Deferred,
    };
    let tx = db.transaction_with_behavior(behavior)?;
    let requested = match &command {
        Command::Init { workspace } => Some(workspace.map(|id| id.to_string())),
        _ => None,
    };
    let ws = store::resolve(&tx, &root, requested)?;
    let output = match command {
        Command::Init { .. } | Command::Status => {
            let count: i64 = tx.query_row(
                "SELECT count(*) FROM memories WHERE workspace=? AND deleted=0",
                [&ws],
                |r| r.get(0),
            )?;
            json!({"workspace_id":ws,"memory_count":count})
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
        Command::Context { task, budget } => context::read(
            &tx,
            &ws,
            task.trim(),
            if budget == 0 { 12000 } else { budget as usize },
        )?,
        Command::Export => {
            store::export(&tx, &ws)?;
            return Ok(());
        }
    };
    tx.commit()?;
    writeln!(io::stdout().lock(), "{output}")?;
    Ok(())
}
