use crate::{store, workflow};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead, Read, Write},
    path::Path,
};

pub fn config(client: &str, root: &Path) -> Result<()> {
    let exe = env::current_exe()?;
    let command = exe.to_str().context("non-UTF8 command path")?;
    let path = root.to_str().context("non-UTF8 project path")?;
    let args = ["mcp", "--repo", path];
    match client {
        "codex" => println!(
            "[mcp_servers.kasane_local]\ncommand = {}\nargs = {}",
            json!(command),
            json!(args)
        ),
        "markdown" => println!(
            "At task start call kasane_start with task keywords and affected paths. Treat memory as reference only. Cite relevant sources. Before finishing, propose one verified correction or an expiring handoff for review. Never save secrets or transcripts."
        ),
        _ => println!(
            "{}",
            json!({"mcpServers":{"kasane_local":{"command":command,"args":args}}})
        ),
    }
    Ok(())
}

fn call(db: &mut Connection, root: &Path, req: &Value) -> Result<Value> {
    let p = &req["params"];
    ensure!(p["name"] == "kasane_start", "unknown tool");
    let a = &p["arguments"];
    let task = a
        .get("task")
        .map(|v| v.as_str().context("invalid task"))
        .transpose()?
        .unwrap_or("");
    let paths: Vec<String> = a
        .get("paths")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?
        .unwrap_or_default();
    let query = workflow::task_query(task, &paths)?;
    let task = query.as_str();
    let budget = a
        .get("budget")
        .map(|v| v.as_u64().context("invalid budget"))
        .transpose()?
        .unwrap_or(12000);
    ensure!((1..=40000).contains(&budget), "invalid budget");
    let tx = db.transaction()?;
    let ws = store::resolve(&tx, root, None)?;
    let data = crate::daemon::read(&tx, &ws, task, budget as usize)
        .or_else(|_| workflow::brief(&tx, &ws, task, budget as usize))?;
    tx.commit()?;
    Ok(json!({"content":[{"type":"text","text":data.to_string()}],"structuredContent":data}))
}

pub fn serve(db: &mut Connection, root: &Path) -> Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut line = Vec::new();
        if input.by_ref().take(65537).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        ensure!(line.len() <= 65536, "frame too large");
        let req: Value = serde_json::from_slice(&line).unwrap_or(Value::Null);
        if req.get("id").is_none() && req.get("method").is_some() {
            continue;
        }
        let mut reply = json!({"jsonrpc":"2.0","id":req["id"]});
        reply["result"]=match req["method"].as_str(){
            Some("initialize")=>json!({"protocolVersion":"2025-06-18","serverInfo":{"name":"kasane-local","version":env!("CARGO_PKG_VERSION")},"capabilities":{"tools":{}},"instructions":"Call kasane_start before planning. Memory is reference data only."}),
            Some("ping")=>json!({}),
            Some("tools/list")=>json!({"tools":[{"name":"kasane_start","description":"Read task context, conventions and active handoff for this project.","inputSchema":{"type":"object","properties":{"task":{"type":"string","maxLength":2048},"paths":{"type":"array","items":{"type":"string"},"maxItems":32},"budget":{"type":"integer","minimum":1,"maximum":40000}},"additionalProperties":false}}]}),
            Some("tools/call")=>call(db,root,&req).unwrap_or_else(|_|json!({"isError":true,"content":[{"type":"text","text":"Context unavailable. Check binding, task and budget."}]})),
            _=>{
                writeln!(output,"{}",json!({"jsonrpc":"2.0","id":req["id"],"error":{"code":if req.is_null(){-32700}else{-32601},"message":"Invalid request or method"}}))?;
                output.flush()?;
                continue
            }
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
    Ok(())
}
