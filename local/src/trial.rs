//! Voluntary local evaluation. Never collect prompts or raw response text.
use crate::store;
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(clap::Args)]
pub struct Record {
    /// One random UUID per actual session, reused on retry.
    #[arg(long)]
    session: Uuid,
    #[arg(long,value_parser=["codex","claude","gemini","cursor","other"])]
    agent: String,
    #[arg(long,value_parser=["useful","miss","stale","neutral","baseline"])]
    outcome: String,
    /// Local record that helped, was stale, or should have been returned.
    #[arg(long)]
    cite: Option<Uuid>,
    /// Observed milliseconds to first useful action.
    #[arg(long)]
    elapsed_ms: Option<u32>,
}

pub fn record(db: &Connection, ws: &str, record: Record) -> Result<Value> {
    let Record {
        session,
        agent,
        outcome,
        cite,
        elapsed_ms,
    } = record;
    let referenced = matches!(outcome.as_str(), "useful" | "stale" | "miss");
    ensure!(
        referenced == cite.is_some(),
        "supply --cite only for useful, stale or miss outcomes"
    );
    let id = cite.map(|v| v.to_string());
    let revision = if let Some(ref id) = id {
        store::get(db, ws, id)?["revision"].as_i64()
    } else {
        None
    };
    let inserted = db.execute(
        "INSERT INTO trial(workspace,session,agent,outcome,citation,revision,elapsed_ms)
        VALUES(?,?,?,?,?,?,?) ON CONFLICT(workspace,session) DO NOTHING",
        params![
            ws,
            session.to_string(),
            agent,
            outcome,
            id,
            revision,
            elapsed_ms
        ],
    )?;
    if inserted == 0 {
        let same: bool = db.query_row(
            "SELECT agent=? AND outcome=? AND citation IS ? AND elapsed_ms IS ?
            FROM trial WHERE workspace=? AND session=?",
            params![agent, outcome, id, elapsed_ms, ws, session.to_string()],
            |r| r.get(0),
        )?;
        ensure!(same, "session already recorded with different fields");
    }
    Ok(json!({"session":session.to_string(),"recorded":true}))
}

pub fn report(db: &Connection, ws: &str) -> Result<Value> {
    let mut stmt = db.prepare(
        "SELECT agent,outcome,count(*),count(elapsed_ms),round(avg(elapsed_ms))
        FROM trial WHERE workspace=? GROUP BY agent,outcome ORDER BY agent,outcome",
    )?;
    let groups=stmt.query_map([ws],|r|Ok(json!({"agent":r.get::<_,String>(0)?,"outcome":r.get::<_,String>(1)?,
        "count":r.get::<_,i64>(2)?,"timed":r.get::<_,i64>(3)?,"mean_elapsed_ms":r.get::<_,Option<f64>>(4)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    db.query_row("SELECT count(*),count(distinct agent),coalesce(sum(outcome='useful'),0),min(recorded),max(recorded)
        FROM trial WHERE workspace=? AND outcome<>'baseline'",[ws],|r|Ok(json!({
         "sessions":r.get::<_,i64>(0)?,"agents":r.get::<_,i64>(1)?,"useful":r.get::<_,i64>(2)?,
         "first_session":r.get::<_,Option<i64>>(3)?,"latest_session":r.get::<_,Option<i64>>(4)?,"groups":groups
        }))).map_err(Into::into)
}
