# Kasane local-first preview

The [implementation plan](local-first.md) describes the long-term goals. This release is for a single owner testing with disposable data. Go remains the hosted writer. The Rust CLI runs on the developer's machine. Neither a hosted account nor a running daemon is needed for local work.

## What you can try

1. Follow the [first session](../local/README.md) in a test worktree. If using the archive, set `KASANE` to the absolute path of the extracted executable and skip the build. Set `KASANE_LOCAL_HOME` to a fresh private absolute directory outside your worktrees.
2. Save one decision with a source. Run `finish 'Verify rollback before deploy' --hours 4 --approve`. In a second, unbound worktree, run `init --workspace UUID` with the first local ID. Try `start --task deploy`. Compare with an unrelated repo initialized without that ID. This checks deliberate sharing across repos. No global settings change.
3. Preview imports, hook changes or generated MCP configuration. Review approval digests and paths. Start a foreground daemon per workspace for repeated requests. The optional stdio MCP adapter uses the daemon when available. A fresh CLI process still pays startup costs.
4. For two-device trials, run migration 7 on an isolated Go service and follow the [sync guide](../local/README.md#device-sync-preview). Use a separate home on each device and link both to the same remote UUID. Run one manual sync in each direction before trying the foreground polling loop. A remote link uploads all live records, including locally archived ones. Handoffs and personal defaults stay local.
5. Use **Preview agent context** in the dashboard to rehearse a hosted search without recording usage. Then try the [start API](api.md#local-first-preview). Review the source notes behind misses and stale entries. Counts reflect hosted calls only. The last pull timestamp records a request, with no guarantee that the device applied the changes. Check pending counts and conflicts on the device.

## Speed measurements

**The 100× workflow target remains open.** A larger experiment now checks equivalent context across four paths. The earlier experiment used 100 notes, omitted the parallel control and checked only for two text markers. Its numbers are not comparable with these results.

The new experiment synchronizes 10,000 synthetic service notes and one practice. Each workload interleaves four paths and rotates their order. Each path runs 20 warmups and 200 measured requests per workload, with three independent runs. The benchmark checks the marker, practice, 12,000-character limit and the entire text after normalizing the replica-specific ID in each header. It rejects degraded responses. The table gives the median of the three p95 values in milliseconds. See [4,800 raw samples](benchmark-10k.jsonl) for per-run timings in nanoseconds.

| Path | Changing query | Exact repeat |
| --- | ---: | ---: |
| List workspaces, profile, search | 5.888 | 5.893 |
| Profile and search in parallel | 3.158 | 3.388 |
| Single hosted start | 2.903 | 2.985 |
| Resident local socket | 0.407 | 0.221 |

The local path ran about 14.5× faster than serial MCP for changing identifiers and 26.7× faster for exact repeats. Compared with parallel MCP those ratios are 7.8× and 15.3×. The test ran over loopback on macOS 27.0.1 arm64, Rust 1.101.0 release, Go 1.27.1, PostgreSQL 17.6 and Qdrant 1.19.1. Parallel and combined clients know the workspace. The socket client knows the endpoint. MCP includes conversion of structured SDK output into typed Go results. The socket client opens a fresh Unix connection and decodes JSON directly. Exact repeats can use a one-entry cache. These paths differ in retrieval, accounting and transport. Results cannot isolate the effect of language or establish production network latency.

A separate Python harness ran 2,400 fresh CLI requests and 2,400 cached socket requests over 100, 10,000 and 100,000 synthetic notes. On 10,000 notes the fresh CLI p95 ranged from 4.695 to 9.892 ms including process startup. At 100,000 notes a term matching every note took 38.937 ms p95. The filesystem was warm and other tests ran on the machine. The large hosted comparison covers specific identifiers only.

### Reproduce

Use a disposable database and Qdrant service. These tests write synthetic records and update the index. Set KASANE_TEST_DATABASE_URL and KASANE_TEST_QDRANT_URL in the test shell. Run from the server repository.

```sh
(cd local && cargo build --release --locked && python3 recovery.py && python3 consistency.py)
(cd local && python3 bench.py --sizes 100 10000 100000 && python3 bench.py --daemon --sizes 100 10000 100000)
export KASANE_TEST_LOCAL_BIN="$PWD/local/target/release/kasane-local"
go test -race -count=1 ./...
KASANE_COMPARE=1 KASANE_RECORDS=10000 KASANE_RAW=1 go test -v -count=3 -run '^TestSyntheticContext$' ./internal/server
go vet ./...
```

## Restore and upgrade

**Before upgrading a linked home**, stop polling, daemons and MCP processes. Preserve a private copy of the complete stopped home. Export important information with the previous client while authorized. SQLite schema 5 upgrades standalone workspaces in place. Older clients refuse the upgraded schema. For rollback, open a separate copy of the pre-upgrade snapshot with the old binary. Keep the newer home for reconciliation.

Protocol 2 requires server migration 7. A legacy link has no verifiable generation. It must be replaced, even when its last cursor looks valid. Back up a linked home before upgrading. Do not simply delete the link or change the generation field. Keep the old home separate from every new replica.

1. During a server restore, stop workers and keep public traffic disabled. Restore PostgreSQL and confirm record counts and revisions. A database backup also restores the old generation. With DATABASE_URL set to the restored database, run `kasane rotate-sync-generation --after-restore` before resuming service. Rotate potentially restored or lost credentials and rebuild derived indexes. The command invalidates links across the entire deployment.
2. After the service reopens, a mismatched generation blocks sync and ordinary local reads on contact. A legacy link also blocks normal reads. `status` reports `needs_reset`. Offline devices with no contact can continue to read until a configured lease expires. Disk copies remain readable to the OS account.
3. To rescue unsent work in the old home, supply a current environment key authorized for the pinned workspace and owner. Run `(umask 077 && "$KASANE" sync --recover-drafts > drafts.jsonl)` with a new private output path outside the checkout. This exports only pending live records, including uncertain deliveries. It leaves the old link fenced. Deleted records, history and clean replicas are excluded. Check the exit status before using output.
4. Initialize a fresh private home, bind each project again and pull with `sync --origin HTTPS_ORIGIN --workspace UUID --pull-only`. Compare against the backup and draft export. Reconcile conservatively using reviewed creates and revision-checked edits. An uncertain draft may already exist on the server. Bulk import would create new IDs. A draft-only export cannot recover acknowledged changes newer than the restored backup, so retain independent backups and reconcile against the transaction log.
5. Use the existing Go profile and search operations if combined reads regress. Keep a single hosted writer. Never roll back the active service to an older sync protocol while clients are connected.

## Verification and remaining gates

- The isolated PostgreSQL dump and restore drill verified that a restored generation matched the original before rotation and differed afterward. Two-device tests covered dropped acknowledgements, undelivered writes, read-only scope changes, tombstones, conflicts, draft-only recovery and a new bootstrap after rotation. Go tests passed with the race detector and vet.
- The release passed 22 Rust tests, formatting and Clippy. The SQLite full test limited the database page count. A separate process exited during an uncommitted transaction with a spilled journal. Both drills checked the original record and search index. A stopped schema-4 copy upgraded, rejected the old reader and rolled back via a separate snapshot. The contention test accepted 100 edits, rejected 100 stale writers and checked daemon results after each commit and final deletion.
- The synthetic packing test compared 1,414 fixtures across Go and Rust. It covers text, ordered IDs, matched IDs, Unicode character counts, clipping, required conventions and the 51st-result overflow marker. The separate [hosted reader trial](rust-reader.md) exercises PostgreSQL selection and packing through a supervised Rust worker. Go checks the result against its own query on the same snapshot and retains authorization, rule ranking, accounting and all hosted writes. The timing results above cover the local CLI and the original Go service.
- A local Docker trial with a restricted login and shared PostgreSQL socket exercised the optional reader image. All 60 shadow previews matched, all 60 canary previews served verified results, and the quality report showed zero agent starts. Restarting in off mode removed the reader counters and preserved preview output. This small synthetic trial checks packaging and rollback only.
- The dashboard passed 72 tests and a production build. Isolated client checks verified Codex configuration, Claude stdio connectivity and project hook installation and removal for Codex, Claude and Gemini. Live hook delivery, Linux key storage, real OS credential round trips and a seven-day, 15-session trial across two agents still need verification. Use `rate` and `trial` to record actual outcomes. Synthetic tests do not count.
- Additional work includes broad-query relevance and resource profiling, real network measurements, semantic duplicates and contradictions, real device-loss and power-loss drills, signed distribution and Windows support. Team access needs membership, scoped roles, attribution and revocation tests. No team permissions or hosted Rust cutover are enabled. Require approved shadow traffic, parity, rollback evidence and a canary before any cutover.
