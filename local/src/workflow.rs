use crate::{context, store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, Read},
    path::Path,
    process::Command,
};
use uuid::Uuid;

pub fn brief(db: &Connection, ws: &str, task: &str, budget: usize) -> Result<Value> {
    let handoff: Option<String> = db
        .query_row(
            "SELECT body FROM handoffs WHERE workspace=? AND expires>unixepoch()",
            [ws],
            |r| r.get(0),
        )
        .optional()?;
    let personal: Option<String> = db
        .query_row(
            "SELECT personal FROM defaults WHERE workspace=?",
            [ws],
            |r| r.get(0),
        )
        .optional()?;
    let tail = handoff
        .map(|h| format!("[Session handoff]\n{h}\n\n"))
        .unwrap_or_default();
    let keep = tail.chars().count().min(budget / 4);
    let mut result = context::read(db, ws, task, budget - keep)?;
    let mut text = result["text"].as_str().unwrap().to_owned();
    let mut clipped = result["truncated"] == true;
    let remaining = budget - text.chars().count();
    clipped |= tail.chars().count() > remaining;
    text.extend(tail.chars().take(remaining));
    if let Some(ref id) = personal
        && store::blocked(db, id)?
    {
        result["personal_defaults_blocked"] = json!(true);
    } else if let Some(personal) = personal {
        let remaining = budget - text.chars().count();
        let label = "[Personal defaults, project rules take priority]\n";
        let p = context::read(db, &personal, "", remaining.saturating_sub(label.len()))?;
        if p["characters"] != 0 {
            text.push_str(label);
            text.push_str(p["text"].as_str().unwrap());
            result["personal_workspace"] = json!(personal);
            result["personal_ids"] = p["memory_ids"].clone();
        }
        clipped |= p["truncated"] == true;
    }
    result["characters"] = json!(text.chars().count());
    result["text"] = json!(text);
    result["truncated"] = json!(clipped);
    Ok(result)
}

pub fn history(db: &Connection, ws: &str, id: Uuid) -> Result<Value> {
    let mut stmt=db.prepare("SELECT h.revision,h.snapshot FROM history h JOIN memories m ON h.memory=m.id WHERE m.workspace=? AND m.id=? AND m.deleted=0 ORDER BY h.revision DESC")?;
    let mut rows = stmt.query(params![ws, id.to_string()])?;
    let mut entries = vec![];
    while let Some(r) = rows.next()? {
        let mut fields: Value = serde_json::from_str(&r.get::<_, String>(1)?)?;
        fields["revision"] = json!(r.get::<_, i64>(0)?);
        entries.push(fields);
    }
    Ok(json!(entries))
}

pub fn undo(db: &Connection, ws: &str, id: Uuid, revision: i64, expected: i64) -> Result<Value> {
    let snapshot:String=db.query_row("SELECT snapshot FROM history JOIN memories ON memory=id WHERE workspace=? AND memory=? AND history.revision=? AND deleted=0",params![ws,id.to_string(),revision],|r|r.get(0))?;
    let fields: store::Fields = serde_json::from_str(&snapshot)?;
    let key = store::remember(db, ws, fields.normalize()?, Some(id), Some(expected), None)?;
    store::get(db, ws, &key)
}

pub fn import(
    db: &Connection,
    ws: &str,
    root: &Path,
    file: &str,
    apply: Option<String>,
) -> Result<Value> {
    // Only named, top-level, tracked files. Never walk arbitrary repository trees.
    ensure!(
        matches!(
            file,
            "AGENTS.md" | "CLAUDE.md" | "README.md" | "Cargo.toml" | "go.mod" | "package.json"
        ),
        "unsupported project file"
    );
    let path = root.join(file);
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 65536,
        "requires regular file up to 64 KiB"
    );
    ensure!(
        Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "core.fsmonitor=false",
                "ls-files",
                "--error-unmatch",
                "--",
                file
            ])
            .output()?
            .status
            .success(),
        "file must be tracked"
    );
    ensure!(
        Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "core.fsmonitor=false",
                "check-ignore",
                "--no-index",
                "--",
                file
            ])
            .output()?
            .status
            .code()
            == Some(1),
        "ignored or unavailable"
    );
    let body = fs::read_to_string(path)?;
    let lower = body.to_ascii_lowercase();
    ensure!(
        ![
            "private key",
            "password",
            "bearer ",
            "token=",
            "api_key",
            "secret",
            "sk-"
        ]
        .iter()
        .any(|s| lower.contains(s)),
        "review sensitive fields manually"
    );
    let digest = Sha256::digest(format!("{ws}\0{file}\0{body}"))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let kind = if matches!(file, "AGENTS.md" | "CLAUDE.md") {
        "practice"
    } else if file == "README.md" {
        "memory"
    } else {
        "stack"
    };
    let mut stmt = db.prepare(
        "SELECT id FROM memories WHERE workspace=? AND (source=? OR content=?) AND deleted=0",
    )?;
    let conflicts = stmt
        .query_map(params![ws, file, body], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let Some(review) = apply else {
        return Ok(
            json!({"source":file,"kind":kind,"content":body,"existing":conflicts,"review":digest}),
        );
    };
    ensure!(review == digest, "preview changed; review again");
    ensure!(
        conflicts.is_empty(),
        "duplicate or changed source; edit existing record explicitly"
    );
    let fields = store::Fields {
        kind: kind.into(),
        title: file.into(),
        content: body,
        source: file.into(),
        tags: vec!["import".into()],
    }
    .normalize()?;
    let id = store::remember(db, ws, fields, None, None, Some(digest.clone()))?;
    db.execute(
        "INSERT INTO imports(memory,root,file,digest) VALUES(?,?,?,?)",
        params![id, root.as_os_str().as_encoded_bytes(), file, digest],
    )?;
    store::get(db, ws, &id)
}

pub fn restore(db: &Connection, ws: &str, mut input: impl BufRead) -> Result<Value> {
    let mut count = 0;
    loop {
        let mut line = String::new();
        let n = input.by_ref().take(1048577).read_line(&mut line)?;
        if n == 0 {
            break;
        }
        ensure!(n <= 1048576, "record exceeds 1 MiB");
        let mut record: Value = serde_json::from_str(&line)?;
        if let Some(version) = record.get("version") {
            ensure!(version == 1, "unsupported export version");
            record = record["memory"].take();
        }
        let original = Uuid::parse_str(record["id"].as_str().context("missing id")?)?;
        let fields: store::Fields = serde_json::from_value(record)?;
        store::remember(
            db,
            ws,
            fields.normalize()?,
            None,
            None,
            Some(format!("restore-{original}")),
        )?;
        count += 1;
    }
    Ok(json!({"processed":count}))
}

pub fn review(db: &Connection, ws: &str) -> Result<Value> {
    let mut stmt=db.prepare("WITH scored AS (
        SELECT m.id,m.title,m.updated_at,m.revision,
          count(*) OVER(PARTITION BY lower(trim(title))) AS same_title,
          count(*) OVER(PARTITION BY content) AS same_body,
          EXISTS(SELECT 1 FROM archived WHERE memory=m.id) AS hidden
        FROM memories m WHERE workspace=? AND deleted=0)
        SELECT id,title,revision,same_title,same_body,hidden,unixepoch(updated_at)<unixepoch('now','-90 days')
        FROM scored WHERE same_title>1 OR same_body>1 OR hidden OR unixepoch(updated_at)<unixepoch('now','-90 days')
        ORDER BY updated_at,id LIMIT 100")?;
    let rows = stmt
        .query_map([ws], |r| {
            Ok(
                json!({"id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,
      "revision":r.get::<_,i64>(2)?,"same_title":r.get::<_,i64>(3)?,"same_body":r.get::<_,i64>(4)?,
      "archived":r.get::<_,bool>(5)?,"older_than_90_days":r.get::<_,bool>(6)?}),
            )
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!(rows))
}

pub fn sources(db: &Connection, ws: &str, root: &Path) -> Result<Value> {
    let mut stmt=db.prepare("SELECT m.id,m.revision,i.file,i.reviewed,i.digest FROM imports i
        JOIN memories m ON i.memory=m.id WHERE m.workspace=? AND i.root=? AND m.deleted=0 ORDER BY i.file")?;
    let mut rows = stmt.query(params![ws, root.as_os_str().as_encoded_bytes()])?;
    let mut result = Vec::new();
    while let Some(r) = rows.next()? {
        let file: String = r.get(2)?;
        let digest: String = r.get(4)?;
        let state = match import(db, ws, root, &file, None) {
            Ok(v) if v["review"] == digest => "unchanged",
            Ok(_) => "changed",
            Err(_) => "unavailable",
        };
        result.push(
            json!({"id":r.get::<_,String>(0)?,"record_edited":r.get::<_,i64>(1)?>1,
            "file":file,"reviewed_at":r.get::<_,i64>(3)?,"source":state}),
        );
    }
    Ok(json!(result))
}

pub fn task_query(task: &str, paths: &[String]) -> Result<String> {
    ensure!(paths.len() <= 32, "at most 32 paths");
    let query = format!("{} {}", task, paths.join(" ")).trim().to_owned();
    ensure!(query.len() <= 2048, "task exceeds 2048 bytes");
    Ok(query)
}
