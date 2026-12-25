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
