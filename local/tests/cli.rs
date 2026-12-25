use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    process::{Command, Stdio},
};
use tempfile::TempDir;

struct Fixture(TempDir);
impl Fixture {
    fn new() -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        for path in [
            "api/.git",
            "api/nested/.git",
            "web/.git",
            "unrelated/.git",
            "api/src",
        ] {
            fs::create_dir_all(f.0.path().join(path)).unwrap();
        }
        f
    }
    fn db(&self) -> PathBuf {
        self.0.path().join("data/memory.sqlite3")
    }
    fn cmd(&self, dir: &str, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kasane-local"));
        cmd.current_dir(self.0.path().join(dir))
            .env("KASANE_LOCAL_HOME", self.0.path().join("data"))
            .args(args);
        cmd
    }
    fn ok(&self, dir: &str, args: &[&str]) -> Value {
        let out = self.cmd(dir, args).output().unwrap();
        assert!(
            out.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn fails(&self, dir: &str, args: &[&str], reason: &str) {
        let out = self.cmd(dir, args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && out.stdout.is_empty() && err.contains(reason),
            "{:?} {}",
            args,
            err
        );
    }
}

#[test]
fn explicit_binding_isolates_repos_and_shares_only_on_request() {
    let f = Fixture::new();
    let init = f.ok("api", &["init"]);
    let ws = init["workspace_id"].as_str().unwrap();
    assert_eq!(init, f.ok("api/src", &["init"]));
    f.fails("api/nested", &["status"], "unbound");
    f.fails(".", &["init"], "Git worktree");
    f.fails(
        "web",
        &[
            "init",
            "--workspace",
            "00000000-0000-0000-0000-000000000000",
        ],
        "unknown",
    );
    let a = f.ok(
        "api",
        &[
            "remember",
            "--title",
            "Private",
            "deployment",
            "--key",
            "one",
        ],
    );
    let id = a["id"].as_str().unwrap();
    f.ok("unrelated", &["init"]);
    f.fails("unrelated", &["init", "--workspace", ws], "different");
    f.ok(
        "unrelated",
        &["remember", "--title", "Other", "notes", "--key", "one"],
    );
    f.fails("unrelated", &["get", id], "not found");
    f.fails(
        "unrelated",
        &["forget", id, "--expected-revision", "1"],
        "conflict",
    );
    assert_eq!(
        f.ok("unrelated", &["context", "--task", "deployment"])["text"],
        ""
    );
    f.ok("web", &["init", "--workspace", ws]);
    assert_eq!(f.ok("web", &["get", id]), a);
    assert_eq!(f.ok("web", &["export"]), a);
    symlink(f.0.path().join("api"), f.0.path().join("alias")).unwrap();
    assert_eq!(f.ok("alias", &["status"])["workspace_id"], ws);
}

#[test]
fn retry_edit_delete_and_fts_are_atomic() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    let args = [
        "remember",
        "--title",
        "  Deployment ",
        " exact text\n",
        "--tag",
        " Docker ",
        "--tag",
        "docker",
        "--tag",
        "Go",
        "--source",
        "origin",
        "--key",
        "v1",
    ];
    let a = f.ok("api", &args);
    let id = a["id"].as_str().unwrap();
    assert_eq!(a["content"], " exact text\n");
    assert_eq!(a["tags"], json!(["docker", "go"]));
    assert_eq!(a["title"], "Deployment");
    assert_eq!(a, f.ok("api", &args));
    f.fails(
        "api",
        &["remember", "--title", "Oops", "different", "--key", "v1"],
        "conflict",
    );
    assert_eq!(
        f.ok("api", &["context", "--task", "docker"])["memory_ids"],
        json!([id])
    );
    let edit = [
        "remember",
        "--id",
        id,
        "--expected-revision",
        "1",
        "--title",
        "Proxy",
        "Routing",
    ];
    assert_eq!(f.ok("api", &edit)["revision"], 2);
    f.fails("api", &edit, "conflict");
    assert_eq!(f.ok("api", &["context", "--task", "docker"])["text"], "");
    assert_eq!(
        f.ok("api", &["context", "--task", "\"Routing* (AND) -"])["matched_ids"],
        json!([id])
    );
    f.fails(
        "api",
        &["forget", id, "--expected-revision", "1"],
        "conflict",
    );
    f.ok("api", &["forget", id, "--expected-revision", "2"]);
    f.fails("api", &args, "conflict");
    f.fails("api", &["get", id], "not found");
    assert_eq!(
        f.ok("api", &["context", "--task", "proxy"])["memory_ids"],
        json!([])
    );
    assert_eq!(f.ok("api", &["status"])["memory_count"], 0);
}

#[test]
fn profile_and_task_share_unicode_budget_without_duplicates() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    let p = f.ok(
        "api",
        &[
            "remember",
            "--title",
            "Practice",
            "--kind",
            "practice",
            &"東京".repeat(1000),
        ],
    );
    let a = f.ok(
        "api",
        &[
            "remember", "--title", "Fix", "--source", "incident", "Qdrant",
        ],
    );
    let got = f.ok("api", &["start", "--task", "Qdrant", "--budget", "200"]);
    assert_eq!(got["memory_ids"], json!([a["id"], p["id"]]));
    assert_eq!(got["characters"], 200);
    assert_eq!(got["text"].as_str().unwrap().chars().count(), 200);
    assert!(
        got["text"]
            .as_str()
            .unwrap()
            .contains("Source: incident\nQdrant\n\n")
    );
    assert_eq!(got["truncated"], true);
    assert_eq!(
        f.ok("api", &["context", "--task", "practice"])["memory_ids"],
        json!([p["id"]])
    );
    assert_eq!(f.ok("api", &["context", "--budget", "1"])["text"], "");
    f.fails("api", &["context", "--budget", "40001"], "invalid value");
}

#[test]
fn private_storage_schema_and_binding_checks() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    assert_eq!(
        fs::metadata(f.db()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let root = f.0.path().join("api");
    fs::rename(root.join(".git"), root.join("old")).unwrap();
    fs::create_dir(root.join(".git")).unwrap();
    f.fails("api", &["status"], "marker changed");
    let db = rusqlite::Connection::open(f.db()).unwrap();
    db.pragma_update(None, "user_version", 999).unwrap();
    f.fails("web", &["init"], "unsupported");
    fs::set_permissions(f.db(), fs::Permissions::from_mode(0o644)).unwrap();
    f.fails("web", &["init"], "private");
}

#[test]
fn validation_and_pipe() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    for (title, body) in [("x", "   "), ("!!", "???"), (&"東".repeat(81), "x")] {
        f.fails("api", &["remember", "--title", title, body], "expected");
    }
    let mut child = f
        .cmd("api", &["remember", "--title", "Input", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b" exact\n").unwrap();
    let got = child.wait_with_output().unwrap();
    assert!(got.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&got.stdout).unwrap()["content"],
        " exact\n"
    );
}

#[test]
fn concurrent_writers_agree_on_one_retry_and_rollback_on_error() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    let children: Vec<_> = (0..8)
        .map(|_| {
            f.cmd(
                "api",
                &["remember", "--title", "Test", "consistent", "--key", "same"],
            )
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(f.ok("api", &["status"])["memory_count"], 1);
    let db = rusqlite::Connection::open(f.db()).unwrap();
    db.execute_batch("CREATE TRIGGER force_abort AFTER INSERT ON memories BEGIN SELECT RAISE(ABORT,'forced'); END").unwrap();
    f.fails(
        "api",
        &["remember", "--title", "Error", "interrupted"],
        "forced",
    );
    assert_eq!(f.ok("api", &["status"])["memory_count"], 1);
    assert_eq!(
        f.ok("api", &["context", "--task", "interrupted"])["memory_ids"],
        json!([])
    );
}

#[test]
fn clipped_match_keeps_the_short_convention_intact() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    f.ok(
        "api",
        &[
            "remember",
            "--title",
            "Rule",
            "--kind",
            "practice",
            "Keep this intact.",
        ],
    );
    f.ok(
        "api",
        &["remember", "--title", "Incident", &"a".repeat(2000)],
    );
    let result = f.ok("api", &["context", "--task", "incident", "--budget", "500"]);
    assert_eq!(result["truncated"], true);
    let text = result["text"].as_str().unwrap();
    assert!(text.ends_with("Keep this intact.\n\n"));
    assert!(text.contains("\n\n["));
    assert_eq!(text.len(), 500);
}

#[test]
fn long_match_does_not_displace_matching_practice() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    let p = f.ok(
        "api",
        &[
            "remember",
            "--title",
            "Rule",
            "--kind",
            "practice",
            "Include deploy instructions.",
        ],
    );
    let m = f.ok(
        "api",
        &["remember", "--title", "Deploy", &"deploy ".repeat(1000)],
    );
    for budget in ["150", "250", "500"] {
        let got = f.ok("api", &["context", "--task", "deploy", "--budget", budget]);
        assert_eq!(got["matched_ids"], json!([m["id"], p["id"]]));
        assert_eq!(got["memory_ids"], got["matched_ids"]);
        assert!(
            got["text"]
                .as_str()
                .unwrap()
                .ends_with("Include deploy instructions.\n\n")
        );
    }
}

#[test]
fn linked_worktree_rejects_changed_gitdir_pointer() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture(tmp);
    let root = f.0.path();
    for args in [
        &["init", "-q", "main"][..],
        &[
            "-C",
            "main",
            "-c",
            "user.name=Tester",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-qm",
            "first",
            "--allow-empty",
        ],
        &[
            "-C",
            "main",
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "-q",
            "--detach",
            "../linked",
        ],
    ] {
        assert!(
            Command::new("git")
                .current_dir(root)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let main = f.ok("main", &["init"]);
    f.fails("linked", &["status"], "unbound");
    f.ok(
        "linked",
        &[
            "init",
            "--workspace",
            main["workspace_id"].as_str().unwrap(),
        ],
    );
    assert_eq!(f.ok("linked", &["status"]), main);
    fs::write(root.join("linked/.git"), "gitdir: ../main/.git\n").unwrap();
    f.fails("linked", &["status"], "marker changed");
}

#[test]
fn combining_marks_do_not_split_search_terms() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    let a = f.ok("api", &["remember", "--title", "Dessert", "e\u{301}clair"]);
    for task in ["éclair", "e\u{301}clair"] {
        let result = f.ok("api", &["context", "--task", task]);
        assert_eq!(result["matched_ids"], json!([a["id"]]));
    }
}

fn input(f: &Fixture, args: &[&str], body: &str) -> Vec<Value> {
    let mut c = f
        .cmd("api", args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(body.as_bytes()).unwrap();
    let out = c.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn handoff_mcp_hooks_and_expiry() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    let repo = f.0.path().join("api");
    let settings = repo.join(".codex/hooks.json");
    f.ok("api", &["hooks", "codex"]);
    assert!(!settings.exists());
    fs::create_dir(repo.join(".codex")).unwrap();
    fs::write(
        &settings,
        r#"{"custom":1,"hooks":{"SessionStart":[{"hooks":[]}]}}"#,
    )
    .unwrap();
    f.ok("api", &["hooks", "codex", "--apply"]);
    assert_eq!(
        f.ok("api", &["hooks", "codex", "--apply"])["changed"],
        false
    );
    f.ok("api", &["hooks", "codex", "--apply", "--remove"]);
    let config: Value = serde_json::from_slice(&fs::read(settings).unwrap()).unwrap();
    assert_eq!(
        config,
        json!({"custom":1,"hooks":{"SessionStart":[{"hooks":[]}]}})
    );
    f.ok("api", &["finish", "next deploy"]);
    assert_eq!(f.ok("api", &["start"])["text"], "");
    f.ok("api", &["finish", "next deploy", "--approve"]);
    let data = input(&f, &["hook"], &json!({"cwd":repo}).to_string());
    assert!(
        data[0]["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("next deploy")
    );
    let requests = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kasane_start","arguments":{}}}
"#;
    let result = input(&f, &["mcp"], requests);
    assert_eq!(result.len(), 3);
    assert_eq!(result[1]["result"]["tools"][0]["name"], "kasane_start");
    assert!(
        result[2]["result"]["structuredContent"]["text"]
            .as_str()
            .unwrap()
            .contains("next deploy")
    );
    rusqlite::Connection::open(f.db())
        .unwrap()
        .execute_batch("UPDATE handoffs SET expires=0")
        .unwrap();
    assert_eq!(f.ok("api", &["ask"])["text"], "");
}

#[test]
fn migration_history_undo_repair_restore() {
    let f = Fixture::new();
    let dir = f.db().parent().unwrap().to_owned();
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let db = rusqlite::Connection::open(f.db()).unwrap();
    fs::set_permissions(f.db(), fs::Permissions::from_mode(0o600)).unwrap();
    db.execute_batch(include_str!("../src/schema.sql")).unwrap();
    f.ok("api", &["init"]);
    let entry = f.ok("api", &["remember", "--title", "a", "old"]);
    let id = entry["id"].as_str().unwrap();
    f.ok(
        "api",
        &[
            "remember",
            "--id",
            id,
            "--expected-revision",
            "1",
            "--title",
            "b",
            "new",
        ],
    );
    assert_eq!(f.ok("api", &["history", id])[0]["content"], "old");
    assert_eq!(
        f.ok("api", &["undo", id, "1", "--expected-revision", "2"])["revision"],
        3
    );
    db.execute_batch("DELETE FROM search").unwrap();
    f.ok("api", &["repair"]);
    assert_eq!(
        f.ok("api", &["context", "--task", "old"])["memory_ids"],
        json!([id])
    );
    f.ok("api", &["forget", id, "--expected-revision", "3"]);
    assert_eq!(f.ok("api", &["history", id]), json!([]));
    for _ in 0..2 {
        input(&f, &["restore"], &entry.to_string());
    }
    assert_eq!(f.ok("api", &["status"])["memory_count"], 1);
}

#[test]
fn import_requires_exact_approval_and_rejects_symlinks() {
    let f = Fixture::new();
    let root = f.0.path().join("api");
    for args in [vec!["init", "-q"], vec!["add", "AGENTS.md"]] {
        fs::write(root.join("AGENTS.md"), "Keep private records isolated").unwrap();
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
    }
    f.ok("api", &["init"]);
    let draft = f.ok("api", &["import", "AGENTS.md"]);
    let apply = [
        "import",
        "AGENTS.md",
        "--apply",
        draft["review"].as_str().unwrap(),
    ];
    fs::write(root.join("AGENTS.md"), "Changed").unwrap();
    f.fails("api", &apply, "preview changed");
    fs::write(root.join("AGENTS.md"), "Keep private records isolated").unwrap();
    f.ok("api", &apply);
    f.fails("api", &apply, "duplicate");
    assert_eq!(f.ok("api", &["sources"])[0]["source"], "unchanged");
    fs::write(root.join("AGENTS.md"), "updated").unwrap();
    assert_eq!(f.ok("api", &["sources"])[0]["source"], "changed");
    fs::write(root.join("AGENTS.md"), "secret value").unwrap();
    assert_eq!(f.ok("api", &["sources"])[0]["source"], "unavailable");
    symlink(root.join("AGENTS.md"), root.join("CLAUDE.md")).unwrap();
    f.fails("api", &["import", "CLAUDE.md"], "regular file");
}

#[test]
fn sharing_and_archive_are_explicit() {
    let f = Fixture::new();
    let w = f.ok("api", &["init"]);
    let ws = w["workspace_id"].as_str().unwrap();
    let practice = f.ok(
        "api",
        &[
            "remember",
            "--title",
            "Rule",
            "--kind",
            "practice",
            "Respect boundaries",
        ],
    );
    let id = practice["id"].as_str().unwrap();
    f.ok("web", &["init"]);
    f.fails("web", &["lookup", ws, "Rule"], "allowlist");
    f.ok("web", &["allow", ws]);
    assert_eq!(
        f.ok("web", &["lookup", ws, "Rule"])["memory_ids"],
        json!([id])
    );
    assert_eq!(f.ok("web", &["start"])["text"], "");
    f.ok("web", &["defaults", ws]);
    assert_eq!(f.ok("web", &["start"])["personal_ids"], json!([id]));
    f.ok("api", &["archive", id, "--expected-revision", "1"]);
    assert_eq!(f.ok("web", &["start"])["text"], "");
    assert_eq!(f.ok("api", &["review"])[0]["archived"], true);
    f.ok(
        "api",
        &["archive", id, "--expected-revision", "1", "--restore"],
    );
    f.ok("web", &["allow", ws, "--remove"]);
    f.fails("web", &["lookup", ws, "Rule"], "allowlist");
}

#[test]
fn blocked_defaults_do_not_hide_authorized_project_context() {
    let f = Fixture::new();
    let personal = f.ok("api", &["init"]);
    let id = personal["workspace_id"].as_str().unwrap();
    f.ok(
        "api",
        &[
            "remember", "--kind", "practice", "--title", "Personal", "private",
        ],
    );
    f.ok("web", &["init"]);
    f.ok(
        "web",
        &[
            "remember", "--kind", "practice", "--title", "Web", "project",
        ],
    );
    f.ok("web", &["defaults", id]);
    f.ok("web", &["allow", id]);
    assert!(
        f.ok("web", &["start"])["text"]
            .as_str()
            .unwrap()
            .contains("private")
    );
    rusqlite::Connection::open(f.db()).unwrap().execute(
        "INSERT INTO links(workspace,origin,owner,remote,blocked) VALUES(?,'https://example.org','alice','remote',1)", [id]
    ).unwrap();
    f.fails("web", &["lookup", id, "private"], "replica blocked");
    let brief = f.ok("web", &["start"]);
    assert_eq!(brief["personal_defaults_blocked"], true);
    let text = brief["text"].as_str().unwrap();
    assert!(text.contains("project") && !text.contains("private"));
}

#[test]
fn record_real_sessions_without_prompts_and_keep_citations_scoped() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    f.ok("web", &["init"]);
    let note = f.ok("api", &["remember", "--title", "Proxy", "route headers"]);
    let id = note["id"].as_str().unwrap();
    let session = uuid::Uuid::new_v4().to_string();
    let args = [
        "rate",
        "--agent",
        "claude",
        "--session",
        &session,
        "--outcome",
        "useful",
        "--cite",
        id,
        "--elapsed-ms",
        "405",
    ];
    assert!(!f.cmd("web", &args).output().unwrap().status.success());
    f.ok("api", &args);
    f.ok("api", &args);
    let mut changed = args;
    changed[2] = "gemini";
    f.fails("api", &changed, "already recorded");
    f.ok(
        "api",
        &[
            "rate",
            "--agent",
            "codex",
            "--session",
            &uuid::Uuid::new_v4().to_string(),
            "--outcome",
            "baseline",
        ],
    );
    let report = f.ok("api", &["trial"]);
    assert_eq!(report["sessions"], 1);
    assert_eq!(report["useful"], 1);
    assert_eq!(report["groups"][0]["mean_elapsed_ms"], 405.0);
    assert!(!report.to_string().contains(id));
    assert_eq!(f.ok("web", &["trial"])["sessions"], 0);
    f.ok("api", &["forget", id, "--expected-revision", "1"]);
    let db = rusqlite::Connection::open(f.db()).unwrap();
    assert_eq!(
        db.query_row("SELECT count(citation) FROM trial", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn handoff_evidence_and_paths_match_stdio_and_cli() {
    let f = Fixture::new();
    f.ok("api", &["init"]);
    f.ok("api", &["remember", "--title", "Ingress", "proxy"]);
    f.ok(
        "api",
        &[
            "finish",
            "Check rollout",
            "--evidence",
            "tests passed",
            "--blocker",
            "pending",
            "--next",
            "deploy",
            "--path",
            "a.rs",
            "--approve",
        ],
    );
    let cli = f.ok("api", &["start", "--path", "src/proxy.rs"]);
    let frames = input(
        &f,
        &["mcp"],
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"kasane_start\",\"arguments\":{\"paths\":[\"src/proxy.rs\"]}}}\n",
    );
    assert_eq!(cli, frames[0]["result"]["structuredContent"]);
    for word in ["Ingress", "tests passed", "pending", "deploy", "a.rs"] {
        assert!(cli["text"].as_str().unwrap().contains(word));
    }
}

#[test]
fn legacy_links_require_fresh_bootstrap_and_retain_drafts() {
    let f = Fixture::new();
    let ws = f.ok("api", &["init"]);
    f.ok("api", &["remember", "--title", "Draft", "preserve"]);
    let db = rusqlite::Connection::open(f.db()).unwrap();
    db.execute("INSERT INTO links(workspace,origin,owner,remote) VALUES(?,'https://example.org','owner','remote')",[ws["workspace_id"].as_str().unwrap()]).unwrap();
    f.fails("api", &["sync"], "legacy sync link");
    f.fails("api", &["export"], "replica blocked");
    assert_eq!(f.ok("api", &["status"])["sync"]["needs_reset"], true);
    assert_eq!(
        db.query_row("SELECT content FROM memories", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "preserve"
    );
}

#[test]
fn sqlite_full_rolls_back_authored_record_and_search_index() {
    let f = Fixture::new();
    let ws = f.ok("api", &["init"]);
    let old = f.ok("api", &["remember", "--title", "Safe", "intact"]);
    let db = rusqlite::Connection::open(f.db()).unwrap();
    let pages: i64 = db.query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap();
    db.pragma_update(None, "max_page_count", pages).unwrap();
    let e = db
        .execute(
            "UPDATE memories SET content=?,revision=revision+1 WHERE workspace=?",
            rusqlite::params![
                "replacement ".repeat(5000),
                ws["workspace_id"].as_str().unwrap()
            ],
        )
        .unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(rusqlite::ErrorCode::DiskFull));
    drop(db);
    assert_eq!(f.ok("api", &["get", old["id"].as_str().unwrap()]), old);
    assert_eq!(
        f.ok("api", &["start", "--task", "intact"])["matched_ids"],
        json!([old["id"]])
    );
    assert_eq!(
        f.ok("api", &["start", "--task", "replacement"])["matched_ids"],
        json!([])
    );
}

#[test]
fn offline_expiry_and_clock_rollback_preserve_drafts() {
    let f = Fixture::new();
    let ws = f.ok("api", &["init"]);
    let ws = ws["workspace_id"].as_str().unwrap();
    f.ok("api", &["remember", "--title", "Draft", "preserved"]);
    let db = rusqlite::Connection::open(f.db()).unwrap();
    db.execute("INSERT INTO links(workspace,origin,owner,remote,lease_hours,last_contact,generation) VALUES(?,'https://example.org','owner','remote',1,unixepoch(),'test')",[ws]).unwrap();
    assert_eq!(f.ok("api", &["export"])["content"], "preserved");
    for offset in [-3601, 3601] {
        db.execute("UPDATE links SET last_contact=unixepoch()+?", [offset])
            .unwrap();
        assert_eq!(f.ok("api", &["status"])["sync"]["access_blocked"], true);
        f.fails("api", &["export"], "replica blocked");
        f.fails("api", &["start", "--task", "Draft"], "replica blocked");
    }
    db.execute("UPDATE links SET last_contact=unixepoch()", [])
        .unwrap();
    assert_eq!(f.ok("api", &["export"])["content"], "preserved");
}
