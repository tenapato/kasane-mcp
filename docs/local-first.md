# Kasane local-first implementation plan

See the [preview report](preview.md) for delivered features, measured performance, known gaps and recovery instructions. This document describes the target.

## What should get easier

A developer fixes an incident in a backend, then opens a related frontend with another agent a week later. Before the first edit the second agent sees the deploy order, the reason for it and the source of the fix. The developer can see why that note appeared, correct it, or remove it. Unrelated repositories see none of it. Local work continues during an outage.

Prioritize private decisions, failed approaches, incident fixes, operational constraints and short handoffs. Leave ordinary build instructions in version control. The first audience is one developer switching agents, repositories and machines. Team sharing comes after isolation, attribution and revocation work.

## Measure the outcome

**Target a 100× reduction in p95 elapsed time to usable task context.** Define the timed boundary as a request from a client with a working directory and task through receipt and decoding of the final budgeted context, including project selection, authorization where applicable, retrieval, packing and transport. Start the CLI timer before process creation. For a daemon include IPC and the real caller. Exclude model generation, initial indexing, onboarding and one-time installation. Report those separately. A faster query alone cannot establish this outcome.

1. Freeze fixtures at 100, 10,000 and 100,000 records, with a second unrelated workspace. Include uncommon identifiers, common terms, ambiguous terms, punctuation, accents, corrections, empty results, mixed profile lengths and deleted records. Record corpus version, query set, required and forbidden IDs, revision, machine, region, network, versions and build flags.
2. Measure the existing healthy remote MCP workflow with a warm connection. Resolve the workspace, load the profile, search, then merge and pack client-side to the same 12,000-character cap. Also time a known-workspace parallel client and a single combined remote call once available. Use an isolated instance with identical seeds. Never slow the control deliberately. Record degraded PostgreSQL fallback separately. One earlier three-call observation of 438 ms during degradation is illustrative only.
3. Interleave control and candidate runs, 20 warmups and at least 200 measured calls per workload on each of three runs. Record wall-clock p50/p95/p99, errors, misses, output characters, memory, CPU and bytes transferred. Separate cold process, cold OS cache, warm CLI, warm daemon, retries and concurrent writes. A timeout counts as a failure. Publish raw timings without user prompts. Report each workload, including regressions.
4. Compute healthy workflow p95 divided by candidate p95 on matched workloads. Require at least 100 on each representative warm workload before claiming the target. At 438 ms the corresponding budget would be 4.38 ms. First milestone is under 20 ms p95 for warm CLI on 10k rows. Profile before adding a daemon. Compare Go and Rust only on the same hardware, data, algorithm and transport.
5. Require every mandatory convention that fits, zero wrong-workspace or deleted hits, truthful overflow indicators, no regression in labeled recall@5, and no lost acknowledged writes in fault tests. Measure time to first useful agent action separately. Keep a slow correct fallback available.

**Usefulness test.** Seed 12–15 verified notes for a real two-repo product with permission. Over seven days and 15 tasks across at least two agents, log whether a cited memory prevented a repeated explanation, avoided a mistake or skipped investigation. Record misses where a useful note existed, stale hits, corrections and voluntary saves. Compare with the repo instructions alone. Five useful sessions justify expanding the workflow. At three or four, tune it and repeat. Below three, interview users before building more infrastructure. No raw prompts or full conversations in telemetry.

## Architecture and delivery order

Each numbered milestone can ship independently after its checks pass. Keep the existing Go API, remote MCP, PostgreSQL, Qdrant and separately distributed web UI available throughout. No service is required for standalone local use.

### 1. Local Rust engine and CLI

- Build one Unix CLI under `local/` with a locked Cargo graph, bundled SQLite and FTS5. Use a distinct executable name while the Go binary owns `kasane`. Keep command parsing, storage and retrieval separate. Package release builds for macOS and Linux, then add Windows with native user-private storage and permission tests.
- Bind the nearest Git worktree explicitly to a local workspace. Allow two checkouts to share one workspace by explicit ID. Keep bindings outside the repo. Never guess based solely on name, remote URL or a checked-in config. Unbound nested repos and new worktrees fail closed.
- Start with init, remember, context and inspection. Add revision-checked edit and forget, export/restore and repair. Use a transaction for authored text, metadata, revision, FTS and later the outbound operation. Retain UUIDs, types, source, normalized tags, validation bounds, retry keys and character budgets. Treat retrieved content as reference data.
- Combine ranked matches and profile in one snapshot, deduplicate, bound output and return sources, IDs and truncation. Test restarts, concurrent writers, busy DB, crash recovery, schema compatibility, Unicode, short budgets, isolation, immediate read-after-write and restore.
- Run the release benchmark on every design change. Keep all writes local until milestone 4. No automatic access to the hosted account.

### 2. Useful first session and reliable capture

- Provide `init` suggestions from user-selected manifests, Markdown, AGENTS.md and CLAUDE.md. Preview facts, provenance, duplicate candidates and conflicts before importing. Skip secrets, ignored files, generated output and arbitrary executable content. Preserve hand-authored files.
- Add `start --task ... --paths ...`, `ask` and `finish` over the same library. Start selects a small task brief. Finish proposes a correction, verified lesson or expiring handoff with changed files, tests, blockers and next action. Record who approved it, evidence and last verification date. Never infer a permanent rule from one session without explicit policy.
- Add opt-in client adapters for Codex, Claude Code, Gemini and Cursor. Verify supported lifecycle events per client. Prefer a bounded startup hook where available, with lazy task lookup when paths become known. Offer a local stdio MCP adapter, CLI and explicitly generated Markdown for clients without hooks. Dry-run installation, back up edited config, mark managed sections and support uninstall. No automatic changes to a repo or global config.
- Demonstrate that agent B retrieves agent A’s fix in a different bound repo without a reminder. If hooks fail, skip injection with a visible diagnostic. Run the 15-session trial here.

### 3. Faster reads and trustworthy search

- Instrument time spent in project resolution, process startup, SQLite, packing, MCP transport, auth and remote hydration. Add a single scoped remote context operation via MCP and HTTP. Keep existing tools compatible. Batch rehydration and merge pending revisions from PostgreSQL. Verify deletes and moves never leak through stale vectors. Audit fallback status and recovery before accepting a healthy baseline.
- If startup dominates, add an optional per-user daemon with private local IPC, bounded queue, timeouts, version handshake and CLI fallback. Cache by account, workspace, revision watermark, paths, budget and query. Invalidate at commit, revoke and delete. Never block the primary read on network, sync or inference.
- Compare FTS5, PostgreSQL text search and Qdrant on the labeled set. Improve token handling for identifiers, plurals and synonyms. Evaluate Tantivy or optional local embeddings with lexical reranking only if misses justify size, latency and maintenance cost. Keep an exact search mode. Retire Qdrant only after parity, a rebuild drill and a tested rollback.
- Integrate Kaname as an optional reranker over authorized practices. Preserve required and path-specific rules, disclose coverage, evidence, model version and fallback. Begin with keyword relevance. Evaluate a shared Rust library against the existing service before embedding. Keep training opt-in, separate agent labels from human evaluation and require held-out improvements before promotion.

### 4. Optional sync across devices

- Add login, logout, device status, manual sync and background sync. Keep credentials in OS storage. Require explicit mapping between a local ID and an authorized account/workspace. Never rely on a client binding for server authorization. Standalone databases remain independent.
- Add versioned, scoped push/pull to Go first. Today a supplied ID means update, and forget lacks a revision precondition. Support stable offline create IDs or a durable mapping, operation UUIDs with payload comparison, expected revisions for edits/deletes, a per-workspace ordered change feed and scrubbed tombstones. An indexing outbox is not a sync log.
- Commit local mutations with a durable outbox. Retry with bounded exponential backoff and jitter. Apply pages and advance cursors atomically. Acknowledge only after server commit. Replays return the same outcome. Keep conflicting versions for review, prevent resurrection after deletion, and require a full snapshot when a cursor expires. Reflect moves as removal plus authorized insertion.
- PostgreSQL is authoritative for shared revisions. Local unsynced edits remain visible and labeled pending. Display last success, queue depth, conflicts and freshness. Stop sync on permission failure, isolate caches by identity and purge revoked replicas on contact. Offline revocation cannot be instantaneous. Define a bounded offline lease for shared data before enabling it.
- Test duplicate, dropped and reordered messages, interrupted uploads, clock skew, concurrent edits, delete versus edit, expired cursors, device loss, scope changes and account switching. Restore a backup onto a clean machine and reconcile counts and revisions before enabling background sync.

### 5. Memory quality and the private dashboard

- Add optional personal defaults, project decisions, infrastructure notes, incidents and expiring session handoffs using explicit metadata. Project conventions win over personal preferences. Cross-project lookup requires a separate allowlist and deliberate invocation. Show origin and scope for every result.
- Add revision history, undo via a new revision, archive/supersede, last verified date, stale-source checks and a review queue for contradictions and near-duplicates. Distinguish reversible archive from permanent forget. Purge forgotten content from indexes, history, pending exports and caches under a documented retention policy.
- In the private web repo prioritize a guided first successful retrieval, why an item was selected, useful citations, misses, never-used notes, stale items, sync health and conflicts. Track aggregate counters by default. Keep raw query logging off. Label existing token and currency estimates as truncation estimates. Export portable Markdown and versioned JSON with round-trip tests.
- Pilot small-team workspaces only after membership, roles, attribution, invitation, audit, revocation, per-member key scopes and negative isolation tests cover every API, MCP tool, sync path and dashboard view.

### 6. Rust server migration and distribution

- Keep the Go server as the compatibility reference. Share fixtures for request validation, Unicode packing, retries, sessions, grants, moves, usage, degraded mode, invitations and decision feedback. Profile under load and compare operational cost before committing to replacement.
- Extract Rust core, storage, search, sync, agent adapters and CLI into crates as reuse warrants. Port read paths first behind a flag, shadow on approved fixtures and diff normalized responses. Gradually canary reads. Migrate writes only after transactional parity and restore tests. Keep one writer at a time, backward-compatible migrations and an explicit cutback procedure.
- Aim for one installer and one native binary with CLI, daemon, MCP and optional serve modes. If Go remains cheaper and meets targets, keep it behind the stable protocol. Publish platform artifacts with checksums, upgrade and downgrade tests, and migration notes.

## Release and rollback

Before every release test a clean install, migration from the preceding schema, power interruption during commit, a full disk, lock contention, offline startup, index rebuild and backup restore. Keep synthetic tests in CI, controlled performance jobs on stable hardware and noisy timings out of merge gates. Block release on isolation errors, corruption, silent overwrites or data loss. Canary locally, then on an opt-in workspace, then expand gradually. Disable a failing adapter or sync worker independently, preserve pending operations, and fall back to the prior compatible reader. Restore from a verified snapshot into a separate location if corruption is detected. Never overwrite the only copy.
