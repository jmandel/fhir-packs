# `tx.fhir.org` Capture Sync, Sanitization & Packaging Runbook

Reusable, read-only pipeline for pulling a 24-hour `tx.fhir.org` nginx traffic capture from a production VM, packaging it into a sanitized single-SQLite `.zip` archive, auditing it for leaks/integrity, and uploading it to GCS.

All three scripts live in this directory (`tools/traffic/archive/`):

- [`pull_capture.py`](pull_capture.py) — read-only incremental VM snapshot puller (`umask 077`, `stat`-pinned slicing, hardlink dedup, SHA-256 body verification).
- [`build_clean_archive.py`](build_clean_archive.py) — ephemeral-salt sanitizer, single-file SQLite packager, neutral `README.md` generator, `MANIFEST.sha256`, and `.zip` builder.
- [`audit_clean_archive.py`](audit_clean_archive.py) — post-packaging SQLite integrity, leak sweep, verbatim README snippet execution, `MANIFEST.sha256`, and `unzip -tq` verifier.

**Prerequisites:** Python 3.11+ (`orjson` optional for ~5× faster JSONL parsing), `sqlite3`, `zip`, `unzip`, `sha256sum`, and Node.js 22.5+ (for verifying the `node:sqlite` README snippet).

---

## Pre-Flight Check on the VM (Read-Only)

Verify capture service status, run deadline/closure, disk usage, segment counts, and nginx log rotation before pulling. Never write, truncate, or restart services on the VM.

```bash
VM_USER="you"
VM_IP="<tx-server-public-ip>"
SSH_KEY="$HOME/.ssh/google_compute_engine"

ssh -T -i "$SSH_KEY" -o BatchMode=yes "${VM_USER}@${VM_IP}" -- "sudo -n sh -c '
  systemctl is-active fhirsmith.service tx-nginx-capture.service tx-nginx-capture.socket || true
  cat /var/lib/private/tx-nginx-capture/deadline 2>/dev/null || echo \"(no deadline)\"
  cat /var/lib/private/tx-nginx-capture/closed   2>/dev/null || echo \"(still open)\"
  df -h /var/lib/private/tx-nginx-capture /opt/NodeServer/data/logs /var/log/nginx
  ls /var/lib/private/tx-nginx-capture/capture-*.jsonl | wc -l
  ls -lh /var/log/nginx/access.log* /var/log/nginx/error.log*
'"
```

Wait until `/var/lib/private/tx-nginx-capture/closed` exists (and `journalctl -u tx-nginx-capture.service` logs `capture closed: run deadline`) if you want a complete 24-hour window.

---

## Step 1 — Incremental Read-Only Pull (`pull_capture.py`)

Pull all capture segments, body indexes, deduplicated `.gz` request bodies, active + rotated nginx logs, FHIRsmith daily server logs, event-loop stall dumps, and systemd journals into a private owner-only snapshot directory (`umask 077` → `0700`/`0600`).

### Fresh pull

```bash
RAW_ROOT="/path/to/encrypted-disk/tx-traffic-YYYY-MM-DD"
SNAP="$RAW_ROOT/snapshots/YYYYMMDD-HHMMZ-full24h"

python3 tools/traffic/archive/pull_capture.py \
  --ssh-host "${VM_USER}@${VM_IP}" \
  --ssh-opt "-i $SSH_KEY" \
  --ssh-opt "-o StrictHostKeyChecking=yes" \
  --out-dir "$SNAP" \
  --since-utc "YYYY-MM-DD 00:00:00 UTC" \
  --config-path /etc/nginx/conf.d/fhirsmith-proxy.conf \
  --config-path /etc/nginx/conf.d/fhirsmith-static.conf \
  --config-path /etc/systemd/system/fhirsmith.service \
  --verify
```

### Incremental pull (hardlink dedup against a prior snapshot on the same filesystem)

```bash
python3 tools/traffic/archive/pull_capture.py \
  --ssh-host "${VM_USER}@${VM_IP}" \
  --ssh-opt "-i $SSH_KEY" \
  --out-dir "$SNAP" \
  --prev-snapshot "$RAW_ROOT/snapshots/PREV_SNAPSHOT" \
  --verify
```

If you maintain an executable SSH wrapper script (e.g. a `./remote` script wrapping GCP `HostKeyAlias` and `UserKnownHostsFile`), pass `--ssh-cmd /path/to/remote` instead of `--ssh-host`.

**What `pull_capture.py` guarantees:**
- Pins exact byte sizes via `stat -c '%s %n'` before streaming `head -c <N> | tail -c +<offset+1> | gzip -1`.
- Hardlinks unchanged closed segments, stall dumps, rotated logs, and previously fetched body `.gz` blobs (inode-sorted for HDD locality) from `--prev-snapshot`.
- Verifies a 128 KiB byte-for-byte overlap when extending a grown file; if a live log (such as `nginx/access.log`) rotated across UTC midnight, it automatically falls back to a full fetch from offset 0.
- Decompresses and verifies exact `body_bytes` + `body_sha256` on **every** newly fetched request body blob before writing it atomically.
- With `--verify`, parses all `capture-*.jsonl` and `bodies-index-*.jsonl`, asserts 0 duplicate `request_id`s, 0 unindexed `request_body_file` records, 0 orphan index rows, exact body blob set equality, and cross-checks capture `request_id`s against `nginx/access.log*`.

Raw snapshots are **private** — never upload or share `$SNAP`.

---

## Step 2 — Sanitize & Package Single-SQLite `.zip` (`build_clean_archive.py`)

Consolidate the raw snapshot into a single sanitized, self-contained `.zip` archive with one top-level directory (`tx-fhir-org-24h-YYYY-MM-DD/`). Pass `--keep-staging` so Step 3 can audit the staged files directly without unpacking the `.zip`.

```bash
ARCHIVE_NAME="tx-fhir-org-24h-YYYY-MM-DD"
STAGING="/path/to/disk-with-headroom/pkg-staging"
OUT_ZIP="$RAW_ROOT/${ARCHIVE_NAME}.zip"

python3 tools/traffic/archive/build_clean_archive.py \
  --source "$SNAP" \
  --staging "$STAGING" \
  --output "$OUT_ZIP" \
  --archive-name "$ARCHIVE_NAME" \
  --server-ip "$VM_IP" \
  --keep-staging
```

(`--archive-name`, `--staging`, and `--output` all auto-detect sensible defaults from `--source` if omitted; `--server-ip` can also be supplied via `TX_CAPTURE_SERVER_IP`.)

### Packaged SQLite Schema (`tx-capture-24h.sqlite`)

Single portable SQLite file (`journal_mode=DELETE`, `page_size=4096`, `VACUUM` + `ANALYZE`, zero `-wal`/`-shm`/`-journal` sidecars):

- **`requests`** — 1 row per captured HTTP request (`seq`, `id`, `segment`, `ts_start`, `ts_end`, `msec`, `duration_ms`, `upstream_response_ms`, `scheme`, `host`, `release`, `method`, `path`, `query`, `protocol`, `status`, `upstream_status`, content types, wire/upstream byte counts, `req_body_bytes`, `req_body_sha256`, `req_body_redacted`, `cache_id`/`req_cache_id`/`resp_cache_id`, `fhirsmith_req_id`, `client_ip_tok`, `connection`/`connection_requests`, `user_agent`, sanitized `req_headers_json` & `resp_headers_json`), plus 7 targeted indexes.
- **`bodies`** — deduplicated uncompressed-SHA-256 body store (`sha256`, `raw_bytes`, `compression` = `'zlib'` at level 6 when smaller than raw else `'none'`, `data` BLOB).
- **`stalls`** — sanitized FHIRsmith event-loop stall dumps (`filename`, `worker`, `ts_utc`, `bytes`, `content`).
- **`capture_meta`** — dataset window, counts, byte totals, and sanitization note.

### Ephemeral-Salt Tokenization Rules

A single cryptographically random 32-byte salt (`secrets.token_bytes(32)`) is generated in memory per run and **discarded when packaging exits** (never logged or written to disk). All tokens use `HMAC-SHA256(salt, namespace + "\0" + value)[:12]`:

- **Tokenized / redacted:**
  - Non-loopback client IPv4/IPv6 addresses → `ip_<12hex>` across `requests.client_ip_tok`, IP-bearing headers (`X-Forwarded-For`, `X-Real-IP`, `Forwarded`, `CF-Connecting-IP`, `True-Client-IP`, `Client-IP`, `Via`, etc.), nginx logs, server logs, stall dumps, and `config/*.conf`.
  - Capture server public IP (`--server-ip`) → `<tx-server-ip>`.
  - Sensitive headers (`Cookie`, `Set-Cookie`, `Authorization`, `Proxy-Authorization`, API key/token/session/credential headers, carrier PII `MSISDN`/`IMSI`/`IMEI*`/`X-Nokia-*`/`Charging-Id`, cloud tenant `X-Ms-Workflow-*`, plus any raw `Bearer `/`Basic ` outside `WWW-Authenticate`) → `redacted_tok_<12hex>`.
  - `/auth/*` & OAuth redirect query values (except `return`) and sensitive query params → `redacted_tok_<12hex>`; `/auth/*`, `*/login*`, `*/tokens*` request bodies omitted (`req_body_redacted=1`).
  - Basic-auth usernames and `{auth}` accounts → `user_<12hex>`; `{email}` addresses → `<REDACTED_EMAIL>`; private keys and config secrets → `<REDACTED_PRIVATE_KEY>` / `<REDACTED>`.
- **Preserved intact:**
  - Loopback/unspecified addresses (`127.0.0.1`, `::1`, `0.0.0.0`, `::`).
  - OIDs (`urn:oid:...`, `oid:...`, 5+ segment dotted numeric strings) and FHIR version strings (`4.0.1`).
  - Benign FHIR/HTTP headers (`X-Cache-Id`, `X-System-Cache-Id`, `X-Request-Id`, `WWW-Authenticate`, `Sec-*`, CORS headers) and standard FHIR terminology query parameters (`code`, `system`, `version`, `url`, `includeDesignations`, etc.).

### Neutral Bundled `README.md` Policy

The `README.md` generated inside the `.zip` is **strictly neutral**: it documents capture architecture, time window, counts, schema, sanitization rules, and runnable starter SQL/Python/Node snippets — and **never leads the witness** with incident post-mortems, bug root-cause diagnoses, or hotspot commentary. Keep analysis notes in separate internal reports.

---

## Step 3 — Mandatory Security & Integrity Audit (`audit_clean_archive.py`)

Run the full verification suite against the staged directory and packaged `.zip` **before** uploading or deleting the staging directory:

```bash
python3 tools/traffic/archive/audit_clean_archive.py \
  --staged-root "$STAGING/$ARCHIVE_NAME" \
  --zip "$OUT_ZIP" \
  --server-ip "$VM_IP"
```

What this enforces (exit 0 only when **all** pass):
1. `PRAGMA integrity_check` = `ok`, `journal_mode=delete`, `page_size=4096`, zero `-wal`/`-shm`/`-journal` sidecars.
2. `0` missing body references and `0` orphan rows in `bodies`.
3. Full-DB sweep of every `requests` row and `stalls` row: `0` raw client IPs, `0` raw `--server-ip` literals, `0` unredacted sensitive headers, `0` raw `Bearer`/`Basic`, `0` unredacted `/auth` queries.
4. Full-file sweep of `logs/`, `config/`, and `README.md`: `0` private keys, `0` raw auth/cookie headers, `0` raw client/server IPs, `0` leaked `{email}` addresses.
5. Verbatim execution of **every** `sql`, `python`, and `javascript` code block in the bundled `README.md` (`sqlite3`, `python3`, `node`).
6. `sha256sum -c --quiet MANIFEST.sha256` + `unzip -tq` + exact zip-member-to-manifest parity.

For a fast non-destructive dry check of an existing `.zip` without unpacking:

```bash
python3 tools/traffic/archive/audit_clean_archive.py --zip "$OUT_ZIP" --server-ip "$VM_IP"
```

To run the full deep audit from a `.zip` whose staging directory was already removed, supply a disk-backed `--extract-dir /path/on/disk/audit-tmp`.

### Per-Capture Header & Query Spot-Check (Recommended Before Release)

Every new production capture can contain novel client headers or query keys that were not present in earlier captures. Before shipping, inspect distinct non-standard header names and query parameter keys in the staged SQLite DB:

```bash
sqlite3 "$STAGING/$ARCHIVE_NAME/tx-capture-24h.sqlite" "
SELECT LOWER(json_extract(j.value, '\$[0]')) AS hdr, COUNT(*) AS n
FROM requests, json_each(req_headers_json) AS j
GROUP BY 1
ORDER BY 2 DESC
LIMIT 60;
"
```

If a new PII, tenant-ID, or credential header appears unredacted, add it to `SENSITIVE_HEADERS` (or `IP_HEADERS`) in both `build_clean_archive.py` and `audit_clean_archive.py` and re-run Steps 2–3.

Once Step 3 passes cleanly, remove the staging directory:

```bash
rm -rf "$STAGING/$ARCHIVE_NAME"
```

---

## Step 4 — GCS Upload & SHA-256 Verification

Compute the local archive SHA-256, upload to GCS, and verify the remote object integrity:

```bash
BUCKET="gs://<your-archive-bucket>/tx-captures"

sha256sum "$OUT_ZIP" > "${OUT_ZIP}.sha256"
cat "${OUT_ZIP}.sha256"

# Preferred (Google Cloud CLI >= 390):
gcloud storage cp "$OUT_ZIP" "${OUT_ZIP}.sha256" "${BUCKET}/"
gcloud storage ls -L "${BUCKET}/$(basename "$OUT_ZIP")"

# Or legacy gsutil:
# gsutil -o GSUtil:parallel_composite_upload_threshold=150M cp "$OUT_ZIP" "${OUT_ZIP}.sha256" "${BUCKET}/"
```

`gcloud storage cp` verifies CRC32C/MD5 automatically on transfer; for an end-to-end SHA-256 double-check on the uploaded object:

```bash
gcloud storage cat "${BUCKET}/$(basename "$OUT_ZIP")" | sha256sum
```

---

## Operational Gotchas & Lessons Learned

- **Nginx log rotation across UTC midnight:** A 24-hour capture starting mid-day spans logrotate (e.g., `access.log.1` + `access.log` and `error.log.1` + `error.log`). `pull_capture.py` always stats both active and `.1` files and automatically falls back to a full fetch if an active log rotated between snapshots. `build_clean_archive.py` sanitizes every `access.log*` and `error.log*` file (skipping `.gz` archives).
- **Stage on disk with ≥2× uncompressed headroom (never RAM `/tmp`):** A 24-hour capture expands to ~3–5 GB of staged SQLite + sanitized plain-text logs, and `VACUUM` temporarily doubles SQLite disk usage while rebuilding the file. Always place `--staging` on a disk partition with ≥15 GB free (on this workstation `/tmp` is RAM-backed).
- **Avoid HDD I/O contention during live benchmarks:** Do not run `pull_capture.py`, `build_clean_archive.py`, or `zip` against a spinning archive drive while replay or perf benchmarks are reading from that drive. Keep active replay vocabularies hydrated on SSD (`tools/prod_vocab.py hydrate`) and coordinate benchmark runs via `heavy.lock`.
- **Audit new header/query names on every capture:** Third-party proxies, mobile carriers (`X-Nokia-MSISDN`, `IMEISV`), and cloud workflow engines (`X-Ms-Workflow-Subscription-Id`) periodically inject unexpected headers. Always run the SQL header/query spot-check in Step 3 before publishing a new capture.
- **Keep raw snapshots strictly local and `0700`:** Raw pulls contain un-tokenized client IPs, OAuth query codes, cookies, and auth headers. Only the audited `.zip` from Step 3 is safe to share or upload.
