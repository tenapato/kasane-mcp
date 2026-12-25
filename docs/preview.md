# Kasane local-first preview

The [implementation plan](local-first.md) describes the long-term goals. This release is for a single owner testing with disposable data. Go remains the hosted writer. The Rust binary runs on the developer's machine. Neither a hosted account nor a running daemon is needed for local work.

## What you can try

1. Follow the [first session](../local/README.md) in a test worktree. If using the archive, set `KASANE` to the absolute path of the extracted executable and skip the build. Set `KASANE_LOCAL_HOME` to a fresh private absolute directory outside your worktrees.
2. Save one decision with a source. Run `finish 'Verify rollback before deploy' --hours 4 --approve`. In a second, unbound worktree, run `init --workspace UUID` with the first local ID. Try `start --task deploy`. Compare with an unrelated repo initialized without that ID. This checks deliberate sharing across repos. No global settings change.
3. Preview imports, hook changes or generated MCP configuration. Review approval digests and paths. Start a foreground daemon per workspace for repeated requests. The optional stdio MCP adapter uses the daemon when available. A fresh CLI process still pays startup costs.
4. For two-device trials, run migration 6 on an isolated Go service and follow the [sync guide](../local/README.md#device-sync-preview). Use a separate home on each device and link both to the same remote UUID. Run one manual sync in each direction before trying the foreground polling loop. A remote link uploads all live records, including locally archived ones. Handoffs and personal defaults stay local.
5. Try the hosted [start API](api.md#local-first-preview) and open the private dashboard's memory view. Review the source notes behind misses and stale entries. Counts reflect hosted calls only. The last pull timestamp records a request, with no guarantee that the device applied the changes. Check pending counts and conflicts on the device.

## Speed measurements

**The 100× workflow target remains open.** These are synthetic, warm loopback measurements on an arm64 Mac with macOS 27.0.1, Rust 1.101.0 release, Go 1.27.1, PostgreSQL 17.6 and Qdrant 1.19.1. Each run interleaves three paths, with 20 warmups and 200 timed requests per path and workload. All paths had to return the requested marker and the practice. Degraded search fails the test.

| Query | Run | Three MCP calls p95 ms | One MCP call p95 ms | Unix socket p95 ms | Three calls ÷ socket |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rotating | 1 | 6.303 | 2.859 | 0.273 | 23.1× |
| Rotating | 2 | 4.559 | 1.982 | 0.207 | 22.0× |
| Rotating | 3 | 5.156 | 2.512 | 0.251 | 20.6× |
| Repeated | 1 | 4.878 | 1.986 | 0.134 | 36.5× |
| Repeated | 2 | 5.198 | 2.207 | 0.203 | 25.6× |
| Repeated | 3 | 5.109 | 1.925 | 0.171 | 29.8× |

The control lists workspaces, reads the profile and searches over a warm official MCP client. The combined call knows the remote workspace. The local client knows the socket, opens a new connection per request and decodes the context. A single synchronized corpus holds 100 service notes and one practice. Rotating queries cycle through 100 identifiers. Exact repeats exercise the one-entry cache. MCP validation includes JSON reserialization, while socket responses decode into a typed Go structure. The control does not repack the two responses. Transport, lookup strategy, caching and payload differ. This test cannot attribute speedups to the language or predict WAN, client startup, broad-query relevance or time to first useful agent action.

The separate Python harness runs on 100, 10,000 and 100,000 runbooks in an isolated home. Each path completed 2,400 timed requests with budget, fixture, workspace and ID checks. At 10,000 rows, fresh CLI p95 including process startup ranged from 3.750 to 9.661 ms. A term matching every row at 100,000 records still took 37.814 ms p95. Repeated socket lookups can reuse results. A write invalidation check follows each socket trial.

### Reproduce

Run from the server repo with an isolated PostgreSQL database and a disposable Qdrant service. Test setup creates schemas, writes synthetic records and updates the search index. Never point these tests at production.

```sh
(cd local && cargo build --release --locked && python3 bench.py --sizes 100 10000 100000 && python3 bench.py --daemon --sizes 100 10000 100000)
export KASANE_TEST_LOCAL_BIN="$PWD/local/target/release/kasane-local"
# Set KASANE_TEST_DATABASE_URL and KASANE_TEST_QDRANT_URL for the isolated services.
go test -count=1 ./...
KASANE_COMPARE=1 go test -v -count=3 -run '^TestSyntheticContext$' ./internal/server
go vet ./...
```

## Checks and recovery

- A clean release build passed Rust formatting, Clippy with warnings denied and 16 Rust tests. The isolated Go suite exercised actual PostgreSQL and Qdrant, dropped acknowledgements, canceled operations, concurrent edits, tombstones, key revocation, read-only keys and export after reauthorization. A separate round trip restored all 1,060 records from a 68,575,590-byte versioned JSONL backup into a clean home. The private dashboard passed 69 tests and a production build.
- Stop the daemon, MCP processes and sync loop before upgrading. Preserve a private copy of the entire stopped home and a separate portable export. Opening a bound workspace with the new binary upgrades SQLite to version 4. Older binaries may reject it. To roll back, use the old binary with a separate copy of its pre-upgrade snapshot. Retain the new home for reconciliation. Portable exports recreate records with new IDs and omit bindings, history, permissions and sync state.
- Disable a hook using its original binary path and the removal command. Review backups in the private home. Stop polling independently of the local CLI. If hosted reads regress, use the existing profile/search tools. Keep the schema and receipts intact. Back up PostgreSQL and rehearse restoring it in isolation before adopting migration 6.
- A confirmed read denial blocks local content access through the app until reauthorization. During an outage there is no revocation signal. Local users with disk access can read stored data. A rejected write with a valid read grant leaves export available. Once an upload needs settlement, further pulls require a write key. For download-only trials keep the local workspace free of edits.
- For conflicts, preserve a private export before accepting a remote edit or deletion. If a cursor is ahead of the server, the server returns 409. A restore that reuses or surpasses an old cursor can go undetected. After **any** server rollback stop all old workers, rotate test credentials, retain old homes, export pending work when authorized, initialize fresh homes and pull into empty workspaces. Compare records and reapply only reviewed missing changes. Never upload a wholesale export into a restored linked workspace.

## Remaining gates

- Run the seven-day, 15-session usefulness trial across two real agents, including client installation and removal. Measure labeled recall, wrong-project hits and first useful action. Imports currently preview verbatim entries. Provenance checks, structured session evidence, contradiction review and semantic duplicate detection need further work.
- Measure cold starts, parallel remote callers, sustained writes, resource costs, larger matched corpora and real network paths. Record raw samples. Keep Qdrant and the current optional Kaname service until alternatives pass relevance and recovery checks.
- Before unattended deployment, add restore-generation checks, richer device and conflict reporting, OS credential management, a tested device-loss policy, disk-full and power-loss drills and a bounded offline policy. No team access, automatic replica erasure or encrypted local store is provided.
- The package workflow targets macOS and Linux. Windows support, signed distribution, upgrade and downgrade drills, hosted Rust parity fixtures, shadow reads, canary deployment and write cutover remain pending. Keep a single hosted writer until the migration criteria are met.
