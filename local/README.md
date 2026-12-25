# Kasane Local preview

Offline project memory for macOS and Linux. This standalone Rust CLI does not contact the Go service, read agent keys, or install hooks. Its data stays on this machine. The [rollout plan](../docs/local-first.md) covers later integration, sync and migration.

## First session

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

- `context` (alias `start`) returns the stack and practices. Add `--task TEXT` for matches ranked by SQLite FTS5 across titles, bodies and tags. The first 32 distinct alphanumeric terms are literal alternatives. A zero-hit search still returns profile entries. Check `matched_ids` separately from `memory_ids`. One index holds all local workspaces, so other records can affect rank statistics. Only rows in the selected workspace are returned.
- The CLI selects up to 50 ranked matches. Task notes go first, followed by matching profile entries and then other conventions. It normally reserves up to one third for the profile and can expand this to fit the first matching convention alongside at least one character of a task note. IDs are deduplicated. Text includes ID, title and source. Omitted or zero budget means 12,000 Unicode code points, maximum 40,000. Check `truncated` before relying on a partial excerpt. Treat content as reference data.
- `remember --title TITLE BODY` defaults to kind `memory`. Use `--kind practice` or `--kind stack` for the project profile (100 combined). Add repeated `--tag` options. Use a single dash as the body to read exact text from stdin. Never save secrets. A nonempty `--key` makes a create retry safe within this workspace. Changed or forgotten payloads conflict.
- `get UUID` returns authored fields and the current revision. Replace all authored fields with `remember --id UUID --expected-revision N --title TITLE BODY`, resending kind, tags and source. A stale revision fails. `forget UUID --expected-revision N` removes the record from live retrieval and clears its authored fields. This is irreversible at the CLI and does not securely erase disk pages or exported copies.
- `export` writes one JSON object per live record to stdout. Store exports privately. Import, recovery tooling, sync, audit history and encryption at rest are pending. Keep another copy of important information.

The default database is `~/.kasane-local/memory.sqlite3`. To run an isolated trial, set `KASANE_LOCAL_HOME` to an absolute private directory outside your checkout, for example `export KASANE_LOCAL_HOME="$(mktemp -d)"`. The parent must exist. The CLI creates the directory and file with owner-only permissions. Writes commit the record and its search index in the same transaction. A busy database waits up to two seconds. Errors go to stderr with nonzero exit status. Reuse the create key after uncertain results.

## Verification

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
python3 bench.py --sizes 100 10000 100000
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
