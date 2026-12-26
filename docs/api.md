# Kasane API

The HTTP API uses JSON and is rooted at `/api/v1`. Error responses have the shape `{ "error": "human-readable message" }`. IDs are UUID strings and timestamps are RFC3339 values. Collection fields are empty arrays rather than `null`. Authenticated workspace routes and status counts are scoped to the signed-in user, including administrators. Requests for another user's workspace return 404.

## Account session

`POST /api/v1/login` accepts `{ "username": string, "password": string }`. It requires an `Origin` header equal to `PUBLIC_URL`. On success it sets the `kasane_session` HttpOnly cookie and returns `{ "username": string, "csrf_token": string, "role": "admin" | "user" }`.

`GET /api/v1/session` requires the session cookie and returns the username, CSRF token, and role. `POST /api/v1/logout` requires the cookie, matching `Origin`, and `X-CSRF-Token`; it revokes the session and returns `{ "ok": true }`.

All authenticated state-changing owner requests require both the matching `Origin` and `X-CSRF-Token`. Read requests require only the session cookie.

## Waitlist and invitations

`POST /api/v1/waitlist` accepts `{ "name": string, "email": string }`, requires the exact public Origin, and returns 202 `{ "ok": true }` for both new and duplicate addresses. It never creates an account. Public waitlist and invitation acceptance endpoints are rate limited.

Administrator session and CSRF protection are required for mutations under `/api/v1/admin`:

- `GET /admin/waitlist` returns `{ "entries": [{ "id", "name", "email", "created_at", "invited" }] }`.
- `GET /admin/invitations` returns `{ "invitations": [{ "id", "email", "created_at", "expires_at", "accepted_at", "revoked_at" }] }` without tokens.
- `POST /admin/invitations` accepts `{ "email": string }` and returns 201 `{ "invitation": Invitation, "invite_url": string }`. The URL is shown once for manual delivery. Tokens are stored only as hashes, expire after seven days, and can be revoked.
- `DELETE /admin/invitations/{id}` revokes a link. Revocation does not delete an account that already accepted it.

`POST /api/v1/invitations/accept` accepts `{ "token": string, "username": string, "password": string }` with an exact public Origin. Passwords must be 12–72 bytes. A valid invitation atomically creates a regular account bound to the invited email and a private Personal workspace, then consumes the token. It returns 201 `{ "ok": true }`; the new user signs in normally afterward. There is no unrestricted signup endpoint.

## Workspaces and keys

`GET /api/v1/workspaces` returns `{ "workspaces": Workspace[] }`.

`POST /api/v1/workspaces` accepts `{ "name": string }` and returns a `Workspace` with status 201.

`POST /api/v1/workspaces/{workspace}/keys` accepts `{ "name": string, "scope": "read" | "write", "access_mode": "single" | "selected" | "all", "workspace_ids": string[], "can_create_workspaces": boolean }`. Access defaults to `single` and workspace creation to false. For `selected`, pass workspace IDs (maximum 500); the home workspace in the URL is always included. For other modes omit `workspace_ids`. Creation permission requires a multi-workspace write key. `all` includes future workspaces owned by the same user; `selected` additionally gains any workspaces the key creates. Keys are listed and revoked from their home workspace. Returned key metadata includes these access fields. It returns status 201 with `{ "key": Key, "token": string }`. The token is shown only in this response. `GET` on the same path returns `{ "keys": Key[] }`. `DELETE /api/v1/workspaces/{workspace}/keys/{key}` revokes a key and returns `{ "ok": true }`.

## Memories

`POST /api/v1/workspaces/{workspace}/memories` creates a memory. Its body is `{ "title": string, "content": string, "tags": string[], "source": string, "kind": "memory" | "stack" | "practice", "idempotency_key": string }`. `kind` defaults to `memory`; `tags`, `source`, and `idempotency_key` are optional. It returns a `Memory` with status 201.

`GET /api/v1/workspaces/{workspace}/memories` supports `q`, `tag`, `kind`, `limit` (default 50), and `offset` (default 0). Empty `q` lists recently updated memories. It returns `{ "memories": Memory[], "degraded": boolean, "total": number }`.

`GET /api/v1/workspaces/{workspace}/memories/{memory}` returns the current memory. `PUT` accepts the create fields plus `expected_revision` and returns the updated memory. A stale revision returns 409; a missing revision is invalid input (400). `DELETE` returns `{ "ok": true }` and removes the memory from live retrieval immediately; vector cleanup is asynchronous.

A memory includes `id`, `workspace_id`, `kind`, `title`, `content`, `tags`, `source`, `revision`, `indexed_revision`, `indexing_status`, `created_at`, and `updated_at`. Content is preserved verbatim. Titles are limited to 240 bytes, content to 65,536 bytes, and tags to 32 entries of 64 bytes each. The Development profile consists of `stack` and `practice` entries, with a combined maximum of 100 per workspace. Profile entries are searchable and are returned together by `kasane_profile`.

List results report the total matching database count. Ranked Qdrant search results report the number of returned hits in `total`; use `limit` and `offset` for bounded pagination. No semantic model or AI provider is used. Newly written entries may remain `pending` until the worker indexes them; listing and direct reads are immediate.

`POST /api/v1/workspaces/{workspace}/reindex` queues live memories for indexing. `GET /api/v1/status` returns PostgreSQL and Qdrant state, queue counts, memory count, `mcp_url`, and `search_index: { "state": "ready" | "degraded", "reason": string, "message": string, "since": string }`. While the index is degraded (Qdrant unavailable, or a rebuild from PostgreSQL in progress), searches use PostgreSQL full-text search and report `"degraded": true`. Kasane recreates a missing collection and queues a full rebuild when Qdrant has fewer points than PostgreSQL has indexed memories. Reasons are listed in [`operations.md`](operations.md).

## Health

`GET /healthz` is public and returns `{ "status": "ok", "search_index": "ready" | "degraded", "reason": string }`. It stays 200 while search is degraded, because the service still works from PostgreSQL. `GET /readyz` checks PostgreSQL and returns 503 while it is unavailable. The container healthcheck calls `kasane healthcheck`, which checks `/healthz` on `LISTEN_ADDR` and prints any degraded search state into the Docker health log.

## MCP

Connect an MCP client to the root of the dedicated `MCP_PUBLIC_URL` hostname, or `/mcp` for single-host deployments, using `Authorization: Bearer <agent-token>`. Read keys may call retrieval tools; write keys are required for remember, forget, and move. Agents cannot manage keys or delete workspaces.

Use `kasane_workspaces` with `{}` to list accessible workspaces and key permissions. Multi-workspace keys must pass `workspace_id` on every memory, search, context, or profile call. Single-workspace keys can omit it, but cannot select another workspace. No active workspace is stored between calls.

`kasane_workspace_create` accepts `{ "name": string }` and returns the created workspace. It requires the separate creation permission on a multi-workspace write key. Creation and granting access are atomic. Creation is not idempotent: after an ambiguous response, list workspaces before retrying.

`kasane_move` accepts `{ "workspace_id": string, "target_workspace_id": string, "id": string, "expected_revision": integer }`. Both projects must belong to the key owner and be writable by the key. It preserves ID, authored fields, and creation time, increments revision, clears the original create idempotency key, and queues vector reindexing. The source immediately loses access. After an ambiguous response, read the memory in the destination before retrying.

Call `kasane_help` with `{}` for the complete guide. Available tools are `kasane_help`, `kasane_workspaces`, `kasane_workspace_create`, `kasane_move`, `kasane_remember`, `kasane_search`, `kasane_get`, `kasane_context`, `kasane_forget`, and `kasane_profile`. Search is keyword based. `kasane_context` and `kasane_profile` return exact authored text, provenance IDs, character counts, and truncation status. Their character budget defaults to 12,000 and has a maximum of 40,000. Indexing is asynchronous, so writes are durable before they become searchable.

## Context usage estimates

`GET /api/v1/workspaces/{workspace}/usage` returns `{ "days": 30, "totals": { "retrievals", "baseline_tokens", "returned_tokens", "saved_tokens" }, "daily": [{ "date": "YYYY-MM-DD", "retrievals", "baseline_tokens", "returned_tokens", "saved_tokens" }] }`. It requires a session and ownership of the workspace. The series includes today and the previous 29 UTC calendar dates, with zero-filled inactive days.

Only successful `kasane_context` and `kasane_profile` computations are counted. For each call, the baseline is the complete matching text before applying the character budget, including the same provenance headers used in the returned text. Each token estimate is `ceil(Unicode characters / 4)`; estimated saved tokens equal baseline minus returned tokens. Calls returning the full text have zero savings. Context search uses its returned candidate set (at most 50 memories), not all project records.

These figures measure context trimming, not actual model tokenization, avoided research, session deduplication, or billing savings. Protocol/JSON overhead is excluded. Counters start after deployment and are not reconstructed for earlier requests. Aggregates contain no prompts, memory content, or search queries. Accounting failures do not fail retrievals, so unavailable accounting can undercount usage.

## Knowledge map

`GET /api/v1/workspaces/{workspace}/map` is owner-scoped and returns `{ "nodes": Node[], "edges": Edge[], "total": number, "limit": 50, "degraded": boolean }`. It samples the 50 most recently updated live memories. Each node includes `id`, `title`, `kind`, `tags`, `indexing_status`, the number of nonzero vector `dimensions`, and up to eight highest stored `weights` as `{ "dimension": number, "value": number }`. Edges contain `source`, `target`, and `similarity`.

Vectors are retrieved from Qdrant's stored `keywords` sparse vectors. The API rejects vectors whose workspace or revision differs from the canonical PostgreSQL record, or whose record has not completed indexing. Connections use cosine similarity of the raw sparse weights, keeping each node's three strongest neighbors at similarity 0.15 or higher (the union of those choices). This is an exploratory keyword network, not a semantic embedding projection or Qdrant's IDF-adjusted search ranking. Numeric dimensions are keyword identifiers, not readable words. Display coordinates are illustrative.

If Qdrant is unavailable, nodes remain visible with unavailable indexing states and no fabricated connections. Partially available batches can still provide verified connections while `degraded` is true. Empty and pending vectors have no connections. Use the ordinary memory endpoint to read a selected node's full current content.

## All-workspaces overview

The authenticated browser API can combine the signed-in user's workspaces. Administrator status does not grant access to another user's overview or data.

- `GET /api/v1/overview` returns `workspaces` and the live `memory_count` across them.
- `GET /api/v1/overview/usage` returns the same 30-day UTC report as workspace usage, summing all owned workspaces by day. Each retrieval is counted once in its original workspace.
- `GET /api/v1/overview/memories` accepts `q`, `tag`, `kind`, `limit` (up to 50), and `offset`. It returns the ordinary memory search result with each record's `workspace_id`. Search uses PostgreSQL keyword matching; the total reflects the active filters.
- `GET /api/v1/overview/map` samples the 50 most recently updated memories across all owned workspaces. Nodes include `workspace_id`; connections may span those workspaces. The vector freshness checks and similarity method are identical to the workspace map.

The overview is read-only. Use a record's ordinary workspace endpoint to open or change it; those endpoints enforce workspace ownership independently.

## Local-first preview

All agent HTTP endpoints below require a bearer key, use PUBLIC_URL and check the workspace grant on every request. Browser session cookies alone do not authorize these calls. Server logs and metrics exclude raw task queries.

- POST `/api/v1/agent/start` and MCP `kasane_start` accept `workspace_id`, `task`, optional `character_budget`, `paths` and `rules`. Workspace selection follows the existing agent rules. A PostgreSQL snapshot supplies up to 50 lexical note hits and the development profile, including edits awaiting indexing. The result adds `matched_ids` and `selection` to the ordinary packed context. Explicit practice references opt into Kaname with a 300 ms timeout, revision pinning and optional `advice`. A failed decision falls back to deterministic ordering. The existing search tools still use Qdrant with current pending keyword hits and revision checks.
- POST `/api/v1/sync/{workspace}` requires protocol 2. Start with `{"protocol":2,"hello":true}` for identity, generation and effective `writable` capability. It does not download records. Pin the workspace, owner and generation. Send `{"protocol":2,"owner":"NAME","generation":"UUID","after":0}` to read the first page of `events`. Every data request needs those three common fields. HTTP 426 means an incompatible client. HTTP 412 means a stale or missing generation. Stop and bootstrap an empty replica, preserving local drafts. Rotation is mandatory before opening a restored service to traffic. Each event has `cursor`, `id`, `revision`, `removed` and an optional `memory`. Send the last applied cursor as `after`, repeat until empty. Each page contains up to 16 records and approximately 900 KB of JSON. The feed tracks latest state per ID. Gaps from coalescing are valid. Counters increment in the same transaction as authored changes. A move produces a removal at source and an upsert at destination. Tombstones and operation receipts currently have no expiry.
- Use `{"protocol":2,"generation":"UUID","owner":"NAME","push":{"operation":"UUID","id":"REMOTE_UUID","base":0,"delete":false,"fields":{"title":"Note","content":"Body"}}}` for a new record. The write key needs access to the workspace. Use the prior server revision as base for replacement. Delete uses `delete:true` without fields. Successful pushes return revision and identity. A repeated operation with identical normalized input returns its original revision. A different payload or stale revision gives HTTP 409. Settle an uncertain write with `{"protocol":2,"generation":"UUID","owner":"NAME","settle":"OP_UUID"}` using a write key. This returns the committed revision or records a terminal cancellation with revision zero. After cancellation, retry with a new operation ID. Use `receipt` instead of `settle` for read-only inspection. A null revision means no committed outcome was observed, so retain the operation and its mapping. A delayed write may still commit. An interrupted pull can resume from the last committed local cursor.
- GET `/api/v1/workspaces/{workspace}/quality` uses a signed-in owner session. It returns aggregate task starts, nonempty task queries with no matching ordinary notes, records without recorded returns, records unchanged for 90 days, last observed pull request and up to five entries to review. Metrics cover the new hosted start operation only and are best effort. A pull timestamp does not prove successful device synchronization. For workspaces in the [hosted Rust reader trial](rust-reader.md), an optional `reader` object contains `mode`, `matched`, `mismatched`, `failed`, `busy` and `served`. These counters include previews and reset when the process restarts.
- POST `/api/v1/workspaces/{workspace}/preview` uses the owner session and CSRF token. Send `task` and optionally `character_budget`. It returns the hosted lexical task context with IDs and truncation. No agent usage counter, decision-service request or persistent observation is generated. An eligible preview updates only the in-memory reader diagnostics.
