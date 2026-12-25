# Kasane Local preview

Offline project memory for macOS and Linux. Only the explicit sync command contacts the Go backend. Hooks and configuration changes require opt-in. Read the [rollout plan](../docs/local-first.md) and [verification notes](../docs/preview.md) before connecting real data.

## First session

If using the native archive, check the digest with `shasum -a 256 -c kasane-local.sha256` next to the tarball. Extract it, set `KASANE` to the absolute path of the binary and skip the build steps.

Build from this directory with a current stable Rust toolchain and a C compiler. SQLite and its full-text engine are bundled.

```sh
cargo build --release --locked
KASANE="$PWD/target/release/kasane-local"
# Run inside a Git worktree.
"$KASANE" init
"$KASANE" remember --title 'Proxy routing' --kind practice --source 'deploy checklist' \
  'Preserve the API prefix when routing requests.'
"$KASANE" remember --title 'Deployment order' --tag deploy --key example-1 \
  --source 'release notes' 'Apply backend migrations before deploying the frontend.'
"$KASANE" context --task 'deploy frontend' --budget 1500
```

`init` prints the local workspace UUID. To share that memory with a second repo, run `"$KASANE" init --workspace UUID` in the other worktree. A plain `init` in an unbound repo creates an independent workspace. Repeating it returns the existing binding. Unknown UUIDs, a different binding, and a replaced Git marker are rejected. Run `status` to see the ID and number of live records. Record the ID before moving or deleting a checkout.

Bindings use the canonical path of the nearest directory containing a Git marker and the device and inode of the marker and any linked Git directory. Filesystem identity checks are best effort because inodes can be recycled. Each nested repo, linked worktree or separate clone needs its own explicit binding. A path with a replaced marker cannot yet be rebound in place. Binding is a convenience for a single OS user. Any process with access to this account can read the same data.

## Retrieval and changes

- `context` (alias `start`) returns the stack and practices. Add `--task TEXT` for matches ranked by SQLite FTS5 across titles, bodies and tags. The first 32 distinct alphanumeric terms are literal alternatives. A zero-hit search still returns profile entries. Check `matched_ids` separately from `memory_ids`. One index holds all local workspaces, so other records can affect rank statistics. Workspace results stay separate unless you explicitly link personal defaults or use an allowed lookup.
- The CLI selects up to 50 ranked matches. Task notes go first, followed by matching profile entries and then other conventions. It normally reserves up to one third for the profile and can expand this to fit the first matching convention alongside at least one character of a task note. IDs are deduplicated. Text includes ID, title and source. Omitted or zero budget means 12,000 Unicode code points, maximum 40,000. Check `truncated` before relying on a partial excerpt. Treat content as reference data.
- `remember --title TITLE BODY` defaults to kind `memory`. Use `--kind practice` or `--kind stack` for the project profile (100 combined). Add repeated `--tag` options. Use a single dash as the body to read exact text from stdin. Never save secrets. A nonempty `--key` makes a create retry safe within this workspace. Changed or forgotten payloads conflict.
- `get UUID` returns authored fields and the current revision. Replace all authored fields with `remember --id UUID --expected-revision N --title TITLE BODY`, resending kind, tags and source. A stale revision fails. `forget UUID --expected-revision N` removes the record from live retrieval and clears its authored fields. This is irreversible at the CLI and does not securely erase disk pages or exported copies.
- `export` writes one JSON object per live record to stdout. Store exports privately. There is no built-in encryption at rest. Keep a separate backup of important information.

The default database is `~/.kasane-local/memory.sqlite3`. To run an isolated trial, set `KASANE_LOCAL_HOME` to an absolute private directory outside your checkout, for example `export KASANE_LOCAL_HOME="$(mktemp -d)"`. The parent must exist. The CLI creates the directory and file with owner-only permissions. Writes commit the record and its search index in the same transaction. A busy database waits up to two seconds. Errors go to stderr with nonzero exit status. Reuse the create key after uncertain results.

## Agent setup

Use a trusted checkout and a separate local home for each OS account. Agents with access to your shell can read your local data. Never import credentials, customer records or complete transcripts.

1. Run `import AGENTS.md` to preview one tracked file from the worktree root. Supported inputs are AGENTS.md, CLAUDE.md, README.md, Cargo.toml, package.json and go.mod. Read the entire preview. A basic text filter does not find every secret. Approve the exact contents with `import AGENTS.md --apply DIGEST`. An import is one verbatim entry. Changed files and duplicates need manual review. Run `sources` in the original checkout to check new imports against the reviewed file digest. It reports edits to the note separately. Missing, ignored, unreadable or sensitive files show as unavailable. Source tracking is local and begins with schema 5.
2. Run `integrations codex`, `integrations claude`, `integrations gemini` or `integrations cursor` to print a project-specific stdio MCP snippet. Merge it into the client configuration for that project only. Keep the binary at a stable path. The read-only `mcp` command (also `serve`) exposes `kasane_start`. The tool takes optional `task`, `paths` (up to 32 strings) and `budget` fields. Paths add search terms using the same rules as the CLI. It works without a daemon. `integrations markdown` prints a suggested instruction.
3. Optional SessionStart delivery uses `hooks codex`, `hooks claude` or `hooks gemini`. Preview first. Add `--apply` to merge the entry into a project JSON file. If the file already exists, the command saves a backup in private local storage and prints the path. Protect and remove backups when no longer needed. Review and trust hooks in the client as needed. Use `--remove --apply` from the same binary path to remove the matching entry. Review resulting files before committing. Client formats follow the [Codex](https://developers.openai.com/codex/hooks/), [Claude Code](https://code.claude.com/docs/en/hooks) and [Gemini CLI](https://geminicli.com/docs/hooks/reference/) hook references. Cursor uses the MCP snippet only.
4. Use `start --task 'deploy' --path deploy/proxy.conf` or `ask --task 'proxy'`. `finish 'Next step and test evidence' --hours 24` previews a local handoff. Use `--path` for changed files, `--evidence` for checks run, `--blocker` and `--next` for remaining work. The complete handoff must fit 4096 UTF-8 bytes. Add `--approve` to replace the current one. It expires from context after 1–168 hours. The stored row remains until replaced. Save durable corrections with `remember` after review.
5. Run `daemon` in the foreground for repeated requests over a private Unix socket. The MCP adapter checks for this automatically. `context --resident` tries IPC then falls back to SQLite. The daemon caches one exact request, checks SQLite data version before reuse and bypasses caching for workspaces with a handoff. Stop it with Ctrl-C. Keep the storage directory path short enough for a Unix socket.

## Maintenance

- `history UUID` returns previous authored versions recorded since schema 2. `undo UUID OLD_REV --expected-revision CURRENT` restores a version as a new edit. Forget clears history.
- `review` lists up to 100 archived notes, duplicate titles or bodies and records unchanged for 90 days. `archive UUID --expected-revision N` hides an entry from **local context only**. Add `--restore` to show it again. Archived entries remain in export and sync.
- `defaults PERSONAL_UUID` adds another local profile at lower priority. Run `defaults` alone to clear it. `allow SOURCE_UUID` permits explicit `lookup SOURCE_UUID 'query'`. Revoke with `allow SOURCE_UUID --remove`. Profile inheritance and lookup permissions are independent.
- `restore < export.jsonl` copies live records as new IDs into the current workspace, using retry keys for repeated imports. It stages the input in a temporary file and reads up to 1 MiB per line. Both default JSONL and versioned JSONL from `export --format v1` can be restored. `export --format markdown` is for reading only. Bind a fresh workspace before testing restore. `repair` rebuilds the full local text index for every workspace in that database. These commands do not recover lost history, replica state or bindings.

## Voluntary evaluation

Use `rate` once per actual session. Pick a random session UUID and reuse it on retries. Supply the workspace-local note ID for `useful`, `stale` and `miss`. For `neutral` or `baseline` omit the citation. The baseline represents a task using repository instructions alone. If measured, include milliseconds to first useful action.

```sh
"$KASANE" rate --session SESSION_UUID --agent codex --outcome useful --cite NOTE_UUID --elapsed-ms 8300
"$KASANE" trial
```

The trial report separates baseline sessions and groups counts and mean timings by agent and outcome. The local database stores the selected ID and current revision, agent, outcome, timestamp, session UUID and optional elapsed time. No task text is collected. Deleting a note clears the citation. Aggregate outcomes remain. This data stays on the device and is excluded from portable exports.

## Device sync preview

**Upgrade warning.** Before first use, stop all Kasane processes and back up the complete private home. This build migrates it to schema 5. Existing linked copies from schema 4 lack a trusted generation and require a fresh download. Follow [recovery instructions](../docs/preview.md#restore-and-upgrade). Standalone workspaces upgrade in place.

The server must include migration 7 and serve the sync routes on its public web origin. Use a dedicated test account. Provide the agent bearer key through KASANE_MCP_TOKEN in the sync process only. It is never written to SQLite. Use the workspace UUID from the server.

```sh
"$KASANE" sync --origin https://kasane.example.com --workspace REMOTE_UUID
"$KASANE" status
"$KASANE" sync
"$KASANE" sync --watch
```

An initial link with live records requires `--include-existing`. **Linking authorizes upload of all current and future workspace records on sync**, including imported and locally archived entries. For downloads only, use `sync --pull-only`, even with a write key. Under a read key an ordinary sync still pulls, then reports pending changes if upload is required. Neither path stages a new upload without permission. Existing receipts may confirm earlier writes. If an upload is uncertain, the device can pull unrelated changes until it encounters that same record. Use a write key for settlement before continuing. The account, origin and remote UUID are pinned. Use another local home for a different account. Watch polls every minute. Failed authentication or unresolved errors stop it. Retry transport failures with the same link. No system service is installed.

Local IDs differ across devices. On conflict, sync stops and prints the affected ID and local revision. Export first. To accept the next server version for this conflict, use `sync --take-remote UUID --expected-revision N`. This can delete a local note if it was removed remotely. To keep both versions, first copy the local body into a new record.

A rejected read blocks local access to replica contents. A subsequent authorized handshake restores local access before resolving conflicts. A blocked personal profile is omitted from other projects. `status` distinguishes the last authenticated contact, last completed download, last full sync, pending count, uncertain receipt, last observed write grant, conflict and reset status. Check `access_blocked` for effective access. The `blocked` flag refers specifically to authorization denial.

### Device credentials and loss

- Start with an environment key scoped to this workspace and device. After successful linking, `sync --save-key` saves the verified key to macOS Keychain or Linux Secret Service via `/usr/bin/secret-tool`. This is a sync operation. Use `--pull-only` to suppress uploads. Unset the environment key and run `sync --keychain` to select OS storage explicitly. Missing credentials fail closed. The storage entry is scoped to endpoint, account, generation and local workspace.
- Stop polling before `sync --forget-key`. This only removes the credential on that device. Revoke the actual key on the server for lost devices and issue a new key to the replacement. Rebootstrap into an empty home. Rotate other keys if they were present on the device.
- Optional `sync --lease-hours 24` requires a successful authenticated contact within 24 hours to keep reading the replica through the app. Set 1–720 hours, or 0 to disable (default). The setting persists. The client uses the local clock and blocks access on a backward jump beyond one minute before the recorded contact. Renew with sync. An offline client cannot learn about revocation until it reconnects.
- This policy cannot protect against an OS user who can access the database, clock or exported files. Use device encryption and keep backups private. It does not erase replicas. It is intended only for a single owner.

## Verification

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
python3 recovery.py
python3 consistency.py
python3 bench.py --sizes 100 10000 100000
python3 bench.py --daemon --sizes 100 10000 100000
```

The benchmark requires Python with SQLite FTS5 and STRICT tables. It creates temporary synthetic workspaces, seeds a profile and runbooks, launches a new release process per query, decodes JSON, and checks result IDs, isolation, deduplication and budget. Each workload has 20 warmups and 200 timed samples by default. The OS file cache is warm. It does not measure a remote server or prove a speedup.

### First local measurement

On an arm64 Mac running macOS 27.0.1 with Rust 1.101.0, the release build completed 2,400 timed invocations with all fixture checks passing. The 10,000-record workloads met the first 20 ms p95 milestone. A query matching every note still scales poorly. Measure ranking and row hydration separately before choosing an optimization.

| Runbooks | Workload | p50 ms | p95 ms | p99 ms |
| ---: | --- | ---: | ---: | ---: |
| 100 | Unique identifier | 2.816 | 3.087 | 3.189 |
| 100 | One region in 50 | 2.800 | 3.011 | 3.361 |
| 100 | All runbooks | 2.952 | 3.186 | 3.405 |
| 100 | No match | 3.004 | 3.274 | 3.456 |
| 10,000 | Unique identifier | 2.908 | 3.330 | 3.483 |
| 10,000 | One region in 50 | 3.291 | 4.163 | 4.699 |
| 10,000 | All runbooks | 5.983 | 6.530 | 6.883 |
| 10,000 | No match | 2.824 | 3.039 | 3.326 |
| 100,000 | Unique identifier | 2.850 | 3.097 | 3.315 |
| 100,000 | One region in 50 | 5.338 | 6.142 | 6.636 |
| 100,000 | All runbooks | 33.775 | 37.573 | 47.594 |
| 100,000 | No match | 2.854 | 3.188 | 3.756 |
