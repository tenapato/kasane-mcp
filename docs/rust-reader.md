# Hosted Rust reader trial

Use an isolated database and explicitly approved workspaces. This trial checks whether Rust can return the same context as Go. Both engines read PostgreSQL, so enabling it adds work and can increase latency. Go remains the only hosted writer.

## What changes

- With the default `off` setting, the service needs no Rust executable or extra credentials. All modes use the same task SQL. The query selects up to 51 notes by score, recency and ID. It preserves the original presentation order by score, kind, title and ID before clipping to 50 notes.
- In `shadow`, Go serves the response and compares Rust output from the same PostgreSQL snapshot. In `canary`, Rust supplies the result only after the text, character count, ordered IDs, matched IDs and flags agree exactly.
- Only authorized HTTP and MCP task starts without explicit rules and owner context previews are eligible. Go still checks access, validates inputs, handles rule selection and records usage once for an agent start. Previews do not record agent usage.
- A supervised process receives the workspace ID, task, budget, snapshot and protocol identifiers over private pipes. It opens no listener. It gets a credential file path in its environment and no agent token. Treat the executable and its host account as trusted. The worker can read every approved workspace in its view.

## Set up a trial

Build from the repository root after preparing the normal Go service and database migrations.

```sh
cargo build --manifest-path reader/Cargo.toml --release --locked
export RUST_READER_BINARY="$PWD/reader/target/release/kasane-reader"
```

On the same PostgreSQL primary and database as Go, use psql as the schema owner with role creation privileges. Replace the UUID with an approved workspace. This example assumes a trusted public schema and a new, dedicated login. Give the login no additional memberships or grants. Check inherited and public privileges before use.

```sql
CREATE ROLE kasane_reader LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
\password kasane_reader
CREATE VIEW public.kasane_reader_rows WITH (security_barrier=true) AS
  SELECT workspace_id, kind, id, title, content, source, revision, updated_at, deleted, search_vector
  FROM public.memories
  WHERE workspace_id IN ('11111111-1111-4111-8111-111111111111'::uuid) AND NOT deleted;
REVOKE ALL ON public.kasane_reader_rows FROM PUBLIC;
GRANT USAGE ON SCHEMA public TO kasane_reader;
GRANT SELECT ON public.kasane_reader_rows TO kasane_reader;
```

Verify the login separately before enabling it. The worker checks role flags, common table privileges on memories and read access to the view. It cannot establish that the view or every inherited grant is correct. As the reader, verify the following checks return only approved workspace IDs, no other application relations and no role memberships, respectively. Also inspect the view definition as the owner and test with records in an excluded workspace.

```sql
SELECT DISTINCT workspace_id FROM public.kasane_reader_rows;
SELECT DISTINCT table_name FROM information_schema.column_privileges
  WHERE table_schema='public' AND table_name <> 'kasane_reader_rows'
    AND grantee IN (current_user, 'PUBLIC');
SELECT roleid::regrole FROM pg_auth_members WHERE member=current_user::regrole;
```

Store a single PostgreSQL connection string outside the checkout in a file readable only by the service account (mode 0600). Replace the example password. The worker accepts an absolute Unix socket directory or one literal loopback IP address. It uses no TLS. A remote hostname, a replica or a different database cannot be used for this trial.

```text
host=127.0.0.1 port=5432 dbname=kasane user=kasane_reader password=REPLACE_ME sslmode=disable options=-csearch_path=public
```

Start the service with the variables below. The comma-separated UUID list must correspond to the view. A wildcard is invalid. The service validates configuration at startup and starts the worker on the first eligible read.

```sh
export RUST_READER_MODE=shadow
export RUST_READER_WORKSPACES=11111111-1111-4111-8111-111111111111
export RUST_READER_DSN_FILE=/run/secrets/kasane-reader
kasane serve
```

For containers, build with `docker build --target with-reader -t kasane:with-reader .`. The worker is installed at the default path `/usr/local/bin/kasane-reader`. Pass the reader variables explicitly and mount the credential file read-only. Use a shared PostgreSQL socket directory with suitable permissions when the database is in a separate container. Require password authentication for shared sockets. A trust rule lets other clients on that socket impersonate database roles. The default Compose configuration supplies neither the worker nor these settings.

## Observe and roll back

Use the owner preview, then refresh the [quality report](api.md#local-first-preview). The optional `reader` object counts comparisons and previews per workspace on one service process. Counters reset on restart. `matched` includes exact canary results, `served` counts only verified Rust results, and `mismatched` counts differences. `failed` includes connection, snapshot, protocol, timeout and restart cooldown errors. `busy` counts calls that used Go immediately because the single worker was occupied.

The worker uses read-only transactions and a 150 ms statement timeout. The Go supervisor limits an exchange to 300 ms, with a 16 KiB request limit in Rust and a 512 KiB response limit in Go. A bad response, disagreement or timeout stops the worker and delays restart for one second. A failed comparison uses Go. The ordinary Go path can still return a database or request error.

Check mismatches, errors, busy skips and client latency before considering a restart in `canary`. Rehearse rollback by setting `RUST_READER_MODE=off` and restarting. Confirm that task starts still work and the reader field disappears. No data migration is needed to disable the reader. Remove the dedicated view and login when the trial ends. A standalone Rust cutover and Rust writes remain untested.

## Reproduce the integration checks

Use a disposable PostgreSQL cluster where the test account can create schemas and roles, plus a disposable Qdrant instance. Set `KASANE_TEST_DATABASE_URL` to a PostgreSQL URL using 127.0.0.1 and `KASANE_TEST_QDRANT_URL` to the test instance. The integration tests skip portions when the corresponding settings are absent.

```sh
cargo build --manifest-path local/Cargo.toml --release --locked
cargo build --manifest-path reader/Cargo.toml --release --locked
export KASANE_TEST_LOCAL_BIN="$PWD/local/target/release/kasane-local"
export KASANE_TEST_READER_BIN="$PWD/reader/target/release/kasane-reader"
go test -race -count=1 ./...
go vet ./...
```

The hosted test creates a scoped view and login, checks authorization, edits during a snapshot, moved notes, ranked overflow, fallback and usage. Protocol tests also exercise malformed, oversized, late and misdirected replies. These checks use synthetic records.
