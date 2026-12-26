use anyhow::{Result, ensure};
use rusqlite::{Connection, Row};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use unicode_general_category::get_general_category;

#[derive(serde::Deserialize)]
struct Entry {
    id: String,
    title: String,
    source: String,
    content: String,
}
impl Entry {
    fn characters(&self) -> usize {
        self.header().chars().count() + self.content.chars().count() + 2
    }

    fn header(&self) -> String {
        format!("[{}] {}\nSource: {}\n", self.id, self.title, self.source)
    }
}

fn entry(row: &Row) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        title: row.get(1)?,
        source: row.get(2)?,
        content: row.get(3)?,
    })
}

// Treat words as literals. A natural-language task is never an FTS expression.
fn expression(task: &str) -> String {
    let mut seen = HashSet::new();
    task.split(|c: char| {
        !c.is_alphanumeric() && !get_general_category(c).abbreviation().starts_with('M')
    })
    .filter(|s| s.chars().any(char::is_alphanumeric) && seen.insert(*s))
    .take(32)
    .map(|word| format!("\"{word}\""))
    .collect::<Vec<_>>()
    .join(" OR ")
}

#[derive(Default)]
struct Packed {
    text: String,
    ids: Vec<String>,
    characters: usize,
    truncated: bool,
}
impl Packed {
    fn push(&mut self, item: Entry, budget: usize) {
        let header = item.header();
        let n = header.chars().count();
        let remaining = budget - self.characters;
        if n >= remaining {
            self.truncated = true;
            return;
        }
        self.text.push_str(&header);
        self.ids.push(item.id);
        self.characters += n;
        for c in item.content.chars().chain(['\n', '\n']) {
            if self.characters == budget {
                self.truncated = true;
                break;
            }
            self.text.push(c);
            self.characters += 1;
        }
    }
}

pub fn read(db: &Connection, ws: &str, task: &str, budget: usize) -> Result<Value> {
    crate::store::check_access(db, ws)?;
    ensure!(task.len() <= 2048, "task exceeds 2048 bytes");
    let query = expression(task);
    let mut profile_stmt = db.prepare(
        "SELECT id,title,source,content FROM memories
        WHERE workspace=? AND deleted=0 AND id NOT IN (SELECT memory FROM archived) AND kind IN ('stack','practice') ORDER BY kind,title,id",
    )?;
    let profile = profile_stmt.query_map([ws], entry)?;
    let mut out = Packed::default();
    let mut matches = Vec::new();
    if !query.is_empty() {
        let mut stmt = db.prepare(
            "SELECT m.id,m.title,m.source,m.content FROM search
             JOIN memories m ON m.rowid=search.rowid
             WHERE search MATCH ? AND m.workspace=? AND m.deleted=0 AND m.id NOT IN (SELECT memory FROM archived)
             ORDER BY rank, m.id LIMIT 51",
        )?;
        matches = stmt
            .query_map([&query, ws], entry)?
            .collect::<rusqlite::Result<_>>()?;
    }

    // Give conventions their own space even if they also matched the query.
    let more = matches.len() > 50;
    matches.truncate(50);
    let mut conventions = profile.collect::<rusqlite::Result<Vec<_>>>()?;
    let ranks: HashMap<_, _> = matches
        .iter()
        .enumerate()
        .map(|(rank, item)| (item.id.clone(), rank))
        .collect();
    conventions.sort_by_key(|item| ranks.get(&item.id).copied().unwrap_or(usize::MAX));
    matches.retain(|item| !conventions.iter().any(|p| p.id == item.id));
    let mut cap = budget;
    if let (Some(first), Some(rule)) = (matches.first(), conventions.first()) {
        let profile_chars: usize = conventions.iter().map(Entry::characters).sum();
        let min_note = first.header().chars().count() + 1;
        let mut reserve = profile_chars.min(budget / 3);
        // For tiny budgets a third can be smaller than a single source header.
        // Keep the top matching convention whole if both blocks can fit.
        if ranks.contains_key(&rule.id) && rule.characters() + min_note + 2 <= budget {
            reserve = reserve.max(rule.characters());
        }
        // Only charge an extra separator if the last task note will be clipped.
        let task_chars: usize = matches.iter().map(Entry::characters).sum();
        if task_chars + reserve > budget {
            cap = budget.saturating_sub(reserve + 2).max(min_note.min(budget));
        }
    }
    for item in matches {
        out.push(item, cap);
        if out.truncated {
            break;
        }
    }
    if out.truncated
        && !conventions.is_empty()
        && !out.text.ends_with("\n\n")
        && out.characters + 2 <= budget
    {
        out.text.push_str("\n\n");
        out.characters += 2;
    }
    for item in conventions {
        let before = out.ids.len();
        out.push(item, budget);
        if out.ids.len() == before {
            break;
        }
    }
    let matched: Vec<_> = out
        .ids
        .iter()
        .filter(|id| ranks.contains_key(*id))
        .collect();
    Ok(json!({
        "workspace_id": ws, "memory_ids": out.ids, "matched_ids": matched,
        "characters": out.characters, "truncated": out.truncated || more,
        "text": out.text, "degraded": false
    }))
}

// Compare the hosted policy on pre-ranked, synthetic inputs without opening
// any workspace. Local retrieval has its own profile and handoff policy.
#[derive(serde::Deserialize)]
struct Fixture {
    notes: Vec<Entry>,
    profile: Vec<Entry>,
    required: usize,
    budget: usize,
}
fn pack_group(items: Vec<Entry>, budget: usize) -> Packed {
    let mut out = Packed::default();
    for item in items {
        out.push(item, budget);
        if out.truncated {
            break;
        }
    }
    out
}
pub fn shadow() -> Result<()> {
    use std::io::{self, BufRead, Read, Write};
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    loop {
        let mut line = String::new();
        const MAX: u64 = 64 * 1024 * 1024;
        let size = input.by_ref().take(MAX + 1).read_line(&mut line)?;
        if size == 0 {
            return Ok(());
        }
        ensure!(size <= MAX as usize, "fixture too large");
        let Fixture {
            mut notes,
            profile,
            required,
            budget,
        } = serde_json::from_str(&line)?;
        ensure!(
            budget <= 40000
                && required <= profile.len()
                && profile.len() <= 100
                && notes.len() <= 51,
            "invalid fixture"
        );
        let overflow = notes.len() > 50;
        notes.truncate(50);
        let length = |rows: &[Entry]| rows.iter().map(Entry::characters).sum::<usize>() + 2;
        let mut reserve = if profile.is_empty() {
            0
        } else {
            length(&profile).min(budget / 3)
        };
        if required > 0 {
            reserve = budget.min(reserve.max(length(&profile[..required])))
        }
        let mut part = pack_group(notes, budget - reserve);
        if part.truncated
            && part.characters > 0
            && !profile.is_empty()
            && budget - part.characters >= 2
        {
            part.text.push_str("\n\n");
            part.characters += 2;
        }
        let tail = pack_group(profile, budget - part.characters);
        let matched = part.ids.clone();
        part.ids.extend(tail.ids);
        part.text.push_str(&tail.text);
        writeln!(
            out,
            "{}",
            json!({"text":part.text,"memory_ids":part.ids,"matched_ids":matched,
          "characters":part.characters+tail.characters,"truncated":overflow||part.truncated||tail.truncated,"degraded":false})
        )?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn go_format_and_unicode_boundaries() {
        for (budget, n, clip) in [
            (17, 0, true),
            (18, 18, true),
            (21, 21, true),
            (22, 22, false),
        ] {
            let mut out = Packed::default();
            out.push(
                Entry {
                    id: "m1".into(),
                    title: "東京".into(),
                    source: String::new(),
                    content: "e\u{301}🙂".into(),
                },
                budget,
            );
            assert_eq!((out.characters, out.truncated), (n, clip));
            assert_eq!(
                out.text,
                "[m1] 東京\nSource: \ne\u{301}🙂\n\n"
                    .chars()
                    .take(n)
                    .collect::<String>()
            );
            assert_eq!(out.ids.len(), usize::from(n > 0));
        }
    }
}
