# Task 265 — Production `Dockerfile` Smoke Test & `tx-shadow` End-to-End Dry-Run

Verified on **2026-12-08** against `fhirsmith-next` `main` @ `97de7f76` (with two `tx-shadow` bugs discovered during live testing and fixed on branch `task265-prod-shadow`).

---

## 1. Production `Dockerfile` Build & Container Smoke Test

### Build Verification

The existing multi-stage [`Dockerfile`](../../Dockerfile) (`rust:1-bookworm` builder → `debian:bookworm-slim` runtime) built cleanly without modification:

```sh
docker build -t fhirsmith-next:t265-smoke .
```

| Attribute | Verified Value |
| --- | --- |
| Build time (warm base layers, cold crate compile) | `1m 46.3s` (`cargo build --release --locked` finished in `1m 40s`) |
| Final runtime image size | `122,437,700` bytes (`116.8 MiB`) |
| Installed binaries | Stripped `/usr/local/bin/fhirsmith-next` and `/usr/local/bin/tx-import` (`--help` verified) |
| Runtime user / group | `uid=10001(fhirsmith) gid=10001(fhirsmith)` |
| Stop signal | `SIGTERM` |
| Built-in `HEALTHCHECK` | `curl -fsS "${FHIRSMITH_HEALTH_URL}" \|\| exit 1` (`interval=30s`, `timeout=5s`, `start-period=15s`, `retries=3`) |

> **Operational permission note:** Because the container runs as unprivileged UID/GID `10001`, host bind-mounted packages and editions must be world-readable (`chmod -R a+rX`) or owned by `10001:10001`. During our first boot attempt, a host `~/.fhir/packages/hl7.terminology.r4#7.5.0` directory with mode `0700` was cleanly rejected with `Permission denied (os error 13)`, confirming least-privilege enforcement.

### Container Run Configuration

Tested with a read-only root filesystem (`--read-only`), read-only bind-mounted manifest, editions (`editions-r4dev-final/`), FHIR packages, and registries, plus tmpfs for `/tmp` (sessions) and `/var/lib/fhirsmith` (package store):

```sh
docker run -d --name fhirsmith-t265-smoke \
  -p 127.0.0.1:19770:19730 \
  --read-only \
  -v /path/to/etc:/etc/fhirsmith:ro \
  -v /path/to/editions:/usr/share/fhirsmith/editions:ro \
  -v /path/to/packages:/usr/share/fhirsmith/packages:ro \
  -v /path/to/registries/lang.dat:/usr/share/fhirsmith/registries/lang.dat:ro \
  -v /path/to/registries/media-types.xml:/usr/share/fhirsmith/registries/media-types.xml:ro \
  -v /path/to/registries/ucum-essence.xml:/usr/share/fhirsmith/registries/ucum-essence.xml:ro \
  -v /path/to/registries/ucum-common-stu3.json:/usr/share/fhirsmith/registries/ucum-common-stu3.json:ro \
  --tmpfs /tmp:rw,noexec,nosuid,size=64m \
  --tmpfs /var/lib/fhirsmith:rw,uid=10001,gid=10001,size=256m \
  fhirsmith-next:t265-smoke \
  --manifest /etc/fhirsmith/manifest.json
```

Initial manifest (`manifest-v1.json`) loaded **6 editions** (`loinc-2.83.db`, `rxnorm-03022026.db`, `unii-2024-06-22.db`, `cpt-2023-t1.db`, `ndc-20261117-t1.db`, `sct-test-20250909.db`) plus R3 THO (`5.3.0`), R4 Core (`4.0.1`) + THO (`7.5.0`), and R5 Core (`5.0.0`) + THO (`7.5.0`).

### Health, Readiness, Metrics, `SIGHUP`, and `SIGTERM` Results

| Check | Result |
| --- | --- |
| Cold boot to `/readyz` HTTP 200 | `7.46 s` (including initial package-store build of 4,518 CodeSystems & 9,616 ValueSets) |
| Non-root & read-only enforcement | `docker exec id` → `uid=10001(fhirsmith) gid=10001(fhirsmith)`; `touch /etc/fhirsmith/nope` → `Read-only file system` |
| Built-in Docker `HEALTHCHECK` | Reached `healthy` automatically at `10.7 s` (`ExitCode: 0`, `FailingStreak: 0`) |
| `GET /healthz` | HTTP `200`: `{"status":"ok","service":"fhirsmith-next","version":"0.1.0","uptimeSeconds":0}` |
| `GET /readyz` | HTTP `200`: `releases: ["r3","r4","r5","r6"]`, `endpoints: ["/r3","/r4","/r5","/r6"]`, `reloads: 0` |
| Baseline probes (11 calls) | All HTTP `200`: R3/R4/R5/R6 `metadata`, LOINC/RxNorm/CPT `$lookup`, UNII/NDC `$validate-code`, R4/R5 core `$expand` |
| Pre-reload `GET /metrics` | `fhirsmith_up 1`, `fhirsmith_ready 1`, `fhirsmith_reload_total 0`, `fhirsmith_reload_errors_total 0`, labeled `fhirsmith_http_requests_total` |
| **Live `SIGHUP` hot-reload under 16-worker concurrent load** | Atomically replaced `manifest.json` on host (`manifest-v2.json`, adding `omop-20240716.db` + `icd11-icf-2026-01-t1.db`, 6 → 8 editions) and ran `docker kill -s HUP fhirsmith-t265-smoke` mid-flight:<br>• **11,666 / 11,666 requests succeeded (`0` failed requests)**<br>• Catalog swap completed in **`1.46 s`** (`1.59 s` observed via `/metrics`)<br>• `fhirsmith_reload_total 1`, `fhirsmith_reload_errors_total 0`, `fhirsmith_last_reload_timestamp_seconds` updated<br>• New edition immediately live: ICD-11 ICF (`code=b110`) flipped from HTTP `422` → HTTP `200` (`4,684 B`)<br>• Container memory with 8 editions loaded: `988.7 MiB` |
| **Graceful `SIGTERM` drain** | `docker kill -s SIGTERM fhirsmith-t265-smoke` exited cleanly with **`ExitCode=0` in `1.127 s`** (printed `Answer reuse at shutdown`) |

---

## 2. `tx-shadow` End-to-End Live Diff Proxy Dry-Run

### Topology & Matched Editions

A true production shadow-migration topology pairing **FHIRsmith JS PR `#489` (`e8c35bc9`)** as `--primary` against **Rust `fhirsmith-next` (`server-t264b`)** as `--shadow`, with **12 identical `tx-terminology/1` (`editions-r4dev-final/*.db`) editions** (`sct-intl-20260701`, `sct-us-20250901`, `sct-test-20250909`, `loinc-2.83`, `rxnorm-03022026`, `cpt-2023-t1`, `ndc-20261117-t1`, `unii-2024-06-22`, `omop-20240716`, `icd11-{mms,icf,foundation}-2026-01-t1`), R4 Core `4.0.1`, and R4 THO `7.5.0`:

```sh
tx-shadow \
  --listen 127.0.0.1:19771 \
  --primary http://127.0.0.1:19772 \
  --shadow http://127.0.0.1:19773 \
  --max-in-flight 16 \
  --queue-capacity 128 \
  --shadow-timeout-ms 10000 \
  --ignore-metadata \
  --diff-log /tmp/shadow-dryrun.jsonl
```

### Real Production Bugs Uncovered & Fixed During Live Dry-Run

Our first live run through `tx-shadow` uncovered two real gaps in `src/shadow/` that would affect any production deployment serving XML clients or the HL7 FHIR Validator / IG Publisher:

1. **FHIR XML volatile-field normalization (`src/shadow/compare.rs`)**
   - *Observed:* `GET /r4/ValueSet/$expand` with `Accept: application/fhir+xml` logged a false-positive `body` diff (`normalized text body differs`) because `compare_bodies` only parsed JSON and fell back to plain string comparison for XML, leaving `<timestamp value="..."/>` unstripped.
   - *Fix:* Added canonical FHIR XML normalization via `roxmltree` matching the JSON `replay_cmp.py` rules (stripping volatile elements `timestamp`, `id`, `identifier`, `meta`, `date`, `lastUpdated`, `text`, `diagnostics`, order-insensitive `<Parameters>` `<parameter>` normalization with `diagnostics` dropped, UUID/loopback/timing scrubbing, and XPath-style diff location reporting).
2. **`$cache-control` / `X-Cache-Id` session ID translation (`src/shadow/session.rs`, `src/shadow/mod.rs`)**
   - *Observed:* HL7 `validator_cli.jar` (`7.0.6`) opens a session with `POST /r4/$cache-control?mode=start` and sends primary's minted `X-Cache-Id` UUID on all subsequent requests. Because shadow minted an independent UUID, 27/27 subsequent validator calls returned HTTP `404 CACHE_ID_UNKNOWN` on shadow.
   - *Fix:* Added a strictly bounded `SessionMap` (capped at 4,096 concurrent sessions with FIFO eviction and `watch::channel` pending-slot coordination) that pairs `primary_cache_id -> shadow_cache_id` on `mode=start`, rewrites `X-Cache-Id` headers and `cache-id` query/body parameters on outgoing shadow requests off the primary request path, and cleans up entries on `mode=end`.

### Verified Results After Fixes

#### Phases A & B — Live JS PR `#489` Primary vs Rust `server-t264b` Shadow

- **Phase A (Diverse JSON + XML Burst):** 23 requests (2 `/metadata` ignored via `--ignore-metadata`, 17 JSON + 4 XML across `$expand`, SNOMED ECL `$expand`, `$validate-code`, `$lookup`, `$subsumes`, POST `$validate-code`, covering SNOMED CT, LOINC, RxNorm, UNII, CPT, NDC, ICD-11 MMS, UCUM, BCP-47, R4 Core).
- **Phase B (Real HL7 `validator_cli.jar` `7.0.6`):** Validated 5 real `hl7.fhir.us.core#7.0.0` examples and 4 real `hl7.fhir.uv.ips#2.0.0` examples pointing `-tx http://127.0.0.1:19771/r4` (generating 135 HTTP requests including `$cache-control?mode=start` + `X-Cache-Id` session traffic).

```text
primary_requests_total 158
shadow_compared_total 154
shadow_equal_total 154
shadow_diff_total{kind="status"} 0
shadow_diff_total{kind="body"} 0
shadow_diff_total{kind="shadow-error"} 0
shadow_dropped_total 0
shadow_errors_total 0
shadow_in_flight 0
```

- **154 / 154 (`100.0%`) exact parity** (`0` status diffs, `0` body diffs, `0` shadow errors, `0` dropped tasks, `0` primary errors, `0` NDJSON diff lines).

#### Phase C — Intentional Divergence, Secret Redaction, Slow & Down Shadow Resilience

Ran a second `tx-shadow` (`--max-in-flight 2 --queue-capacity 4 --shadow-timeout-ms 150 --snippet-bytes 256`) with JS PR `#489` as primary and a controllable fault-injection shadow server:

| Scenario | Primary Outcome | Shadow / Proxy Verification |
| --- | --- | --- |
| **C1: Body diff + credential redaction + snippet cap** (`?api_key=sk-secret-123&token=tok-xyz`, `Authorization: Bearer ...`, shadow returning `"authorization":"Bearer leak-secret-jwt-999"`, `"api_key":"top-secret-key"`, 600B padding) | HTTP `200` untouched | `kind="body"`, `diff_summary="normalized JSON body differs at $.parameter[0].name"`; query logged as `...&api_key=[REDACTED]&token=[REDACTED]`; `shadow_snippet` redacted to `"authorization":"[REDACTED]","api_key":"[REDACTED]"` and truncated cleanly at `256 B` (`...[truncated]`) |
| **C2: Status diff** (primary `200` vs shadow `404`) | HTTP `200` untouched | `kind="status"`, `primary_status=200`, `shadow_status=404` |
| **C3: Slow shadow backpressure burst** (20 concurrent requests; shadow sleeps `400 ms` > `150 ms` timeout) | **20 / 20 HTTP `200`**, primary `p50=4.8 ms`, `p95=11.9 ms`, `max=11.9 ms` | Non-blocking primary confirmed; bounded queue dropped `14` excess tasks (`shadow_dropped_total=14`); `6` timed out (`shadow-error`) |
| **C4: Down shadow** (shadow stopped → connection refused, 5 requests) | **5 / 5 HTTP `200`**, primary `max=2.7 ms` | `5` `connect error` records logged (`shadow_errors_total=11` total = 6 timeouts + 5 connect errors; `shadow_in_flight=0`) |

Accounting conservation across Phase C: `27 primary_requests_total = 2 shadow_compared_total (1 body + 1 status) + 11 shadow_errors_total + 14 shadow_dropped_total`.

---

## 3. Operator Quick-Start: Running `tx-shadow` Beside `tx.fhir.org` / FHIRsmith JS

### 1. Build `tx-shadow`

```sh
cargo build --release --locked -p fhirsmith-next --bin tx-shadow
```

### 2. Start `fhirsmith-next` as the Shadow Candidate

Run `fhirsmith-next` on a local loopback port (e.g. `127.0.0.1:19730`) with editions and packages matched to your primary server (see [`DEPLOYMENT.md`](../../DEPLOYMENT.md)):

```sh
fhirsmith-next --manifest /etc/fhirsmith/manifest.json
```

### 3. Place `tx-shadow` in Front of Primary (or Behind Caddy/nginx)

```sh
tx-shadow \
  --listen 127.0.0.1:19740 \
  --primary http://127.0.0.1:3000 \
  --shadow http://127.0.0.1:19730 \
  --max-in-flight 32 \
  --queue-capacity 256 \
  --shadow-timeout-ms 5000 \
  --primary-timeout-ms 60000 \
  --ignore-metadata \
  --snippet-bytes 1024 \
  --diff-log /var/log/fhirsmith/shadow-diffs.ndjson
```

*(Replace `--primary http://127.0.0.1:3000` with `https://tx.fhir.org` when replaying CI/validator workloads against the public server. Keep `/shadow/healthz` and `/shadow/metrics` local-only on loopback or behind internal ACLs.)*

### 4. Monitor Parity & Rollout Readiness

```sh
# Liveness & in-flight shadow gauge
curl -fsS http://127.0.0.1:19740/shadow/healthz

# Prometheus metrics (scrape into your existing Prometheus/Grafana stack)
curl -fsS http://127.0.0.1:19740/shadow/metrics

# Inspect live diffs grouped by kind and summary
jq -r '[.kind, .method, .path, .primary_status, .shadow_status, .diff_summary] | @tsv' \
  /var/log/fhirsmith/shadow-diffs.ndjson | sort | uniq -c | sort -rn
```

**Cutover readiness signals:**
- `shadow_diff_total{kind="status"}` and `shadow_diff_total{kind="body"}` remain `0` (or every recorded diff is triaged and explained by known intentional configuration differences).
- `shadow_errors_total` is `0` under peak traffic, and `shadow_dropped_total` stays near `0` (increase `--max-in-flight` / `--queue-capacity` only if shadow has spare capacity; never remove bounds).
- Once parity is verified over a representative production window, switch the reverse proxy upstream from `tx-shadow` (`:19740`) directly to `fhirsmith-next` (`:19730`) and retire `tx-shadow`.
