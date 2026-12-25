# Session store: "database is locked" when several FHIR versions are used at once

Status: fixed (2026-12-22). Found 2026-12-22 while comparing validators against a local server. Seen with the release build of 2026-12-21 13:06. `src/session` and `src/main.rs` were the same in 2f1348b.

## Resolution

- **Shared `DiskBackend` across scopes (`src/session/disk.rs`, `src/session/mod.rs`)**: `DiskBackend::open()` now keeps a weak-reference registry keyed by file identity (`(dev, ino)` on Unix, canonical path elsewhere), so all `SessionStore` scopes opened on the same `session_db` (`/r3`, `/r4`, `/r5`, `/r6`) share a single write connection, a single leader-follower group-commit queue, and a single bounded read-only connection pool (limit 8). Concurrent mutators from different endpoints coalesce into one SQLite `IMMEDIATE` transaction without competing on SQLite's file lock.
- **Retryable 503 on external lock (`src/session/mod.rs`, `src/session/disk.rs`, `src/http/error.rs`)**: SQLite `SQLITE_BUSY` / `SQLITE_LOCKED` errors now surface as `SessionError::Busy` and map to HTTP `503 Service Unavailable` (`Retry-After: 1`) instead of `500`.
- **Verification**:
  - Unit tests (`src/session/tests.rs`): `four_scopes_share_single_disk_backend_and_write_concurrently` and `external_write_lock_returns_busy_not_storage_error` pass (29/29 `session::tests`).
  - Case 1 (forced external `sqlite3` `BEGIN IMMEDIATE` for 7 s): returned `503` (`Resource session store is busy; retry the request`), `0` 500s.
  - Case 2 (10 rounds × 18 s, 4 clients × 4 endpoints = 16 concurrent clients on one `sessions.sqlite` file): **81,468 requests** (6,145–9,382 per round), **0 failures** (`0` 500s, `0` 503s), median **23–35 ms**, longest request **1.45 s** (Round 1) and **0.11–0.84 s** in Rounds 3–10.

## What happens

A request that writes to a session (`$cache-control` start, or any operation that uploads a `tx-resource` with `X-Cache-Id`) sometimes answers 500:

```json
{"resourceType":"OperationOutcome","issue":[{"severity":"error","code":"exception",
 "diagnostics":"Unable to access the resource session store", ...}]}
```

The server's log says `Session store failed: database is locked`. A validator reports this as a terminology error about content that may be fine. Four such lines appeared in one day on a local server that several validation runs shared.

## Reproduce

Needs no terminology. `docs/issues/session_store_locked.py` runs clients that each open a session and then send `CodeSystem/$validate-code` with a new CodeSystem of 200 concepts.

```sh
D=$(mktemp -d -p "$FHIRSMITH_RUNS")      # a real disk, not /tmp
echo '{"listen":"127.0.0.1:19877","session_db":"'$D'/sessions.sqlite"}' > $D/manifest.json
target/release/fhirsmith-next --manifest $D/manifest.json 2> $D/server.log &

# 1. Forced, fails every time: something else holds the write lock for longer than 5 s
(sqlite3 $D/sessions.sqlite "BEGIN IMMEDIATE;" ".shell sleep 7" "COMMIT;" &); sleep 0.5
python3 docs/issues/session_store_locked.py http://127.0.0.1:19877 1 1 r4

# 2. Ordinary clients, 4 on each endpoint: fails now and then, on a busy machine
python3 docs/issues/session_store_locked.py http://127.0.0.1:19877 18 4 r3 r4 r5 r6
grep 'Session store failed' $D/server.log
```

Case 2 failed in 1 of 3 runs (1 of about 3,100 requests in all; that request took 7.1 s). The machine had a load of 29 to 38 on 12 CPUs. In the other two runs the longest requests took 4.9 s and 4.1 s, so just under the limit.

## Cause

`src/main.rs` opens four `SessionStore`s, for `/r3`, `/r4`, `/r5` and `/r6`, on the same `session_db`. Each has its own write connection and its own batch queue (`DiskBackend` in `src/session/disk.rs`). Within one endpoint writes are queued and batched. Between endpoints only SQLite's file lock orders them, with `busy_timeout` of 5 s.

SQLite's waiting is polling, not a queue: a connection that waits can lose its turn again and again to others that write back to back. After 5 s it fails, and `execute_batch` then fails every write of that batch.

The shared file is what makes the difference, not the disk alone. Same machine, 16 clients, 18 s, alternating:

| Setup | Requests | Median | Longest | Failures |
|---|---|---|---|---|
| one server, one file for four endpoints, run 1 | 924 | 121 to 143 ms | 4.9 s | 0 |
| four servers, a file each, run 1 | 5,520 | 40 to 42 ms | 0.8 s | 0 |
| one server, one file for four endpoints, run 2 | 1,529 | 80 to 116 ms | 4.1 s | 0 |
| four servers, a file each, run 2 | 7,960 | 28 to 29 ms | 0.3 s | 0 |

The second setup also has four processes instead of one. 16 clients on a single endpoint of one server had a median of 47 ms, a longest request of 3.4 s and no failure (1,172 requests in 12 s).

## Possible repairs

1. One writer for all four scopes: a single queue and write connection that the four stores share. Then no two connections of the server compete, and batches can combine writes of different endpoints. `scope` is already in each row.
2. A file for each scope. Simple, and the measurement above suggests what it gains, but existing sessions have to be moved or dropped.

A longer `busy_timeout` alone would only make the failure rarer, and requests wait longer. If the lock can still not be had, for example because another program holds it, an answer that a client may repeat (as for `SessionError::StoreFull`) would be better than a 500.

## Done when

- Case 2, repeated 10 times on a busy machine, has no 500, and the longest request is well below 5 s.
- A test opens stores for several scopes on one file and writes from all of them at the same time.
