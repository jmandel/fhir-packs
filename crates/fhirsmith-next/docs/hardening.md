# Load and abuse limits

The server has a set of optional limits for running it where untrusted clients can reach it.
Every limit below is off with a default manifest (`0` means no limit), so a server started
from a default manifest answers legitimate traffic as it did without them. Turn on the ones
a deployment needs in `manifest.json`.

## Manifest options

| Option | Default | When set |
| --- | --- | --- |
| `max_connections` | `0` (unlimited) | At most this many TCP connections are open at once. While that many are open the server accepts no more; new connections wait in the kernel's listen backlog until one closes. No HTTP status is sent. |
| `max_costly_per_client` | `0` (off) | At most this many costly requests (`$expand`, `$batch-validate-code`, `$closure`, and `$validate-code` against a value set that is large or sent with the request) per client are queued or running at once. Another is refused with `429 Too Many Requests`, `Retry-After: 1` and an OperationOutcome with code `too-costly`. A client is its IPv4 address, or the /64 of its IPv6 address. |
| `trust_proxy_headers` | `false` | Per-client limits take the client from the last entry of `X-Forwarded-For` instead of the connection's peer address. If that entry is not an IP address, the peer address is used. `X-Real-IP` is never read. See the prerequisite below. |
| `session_max_count` | `0` (unlimited) | At most this many open sessions (`$cache-control` `start`) per endpoint (`/r4`, `/r5`). A start beyond it first prunes expired sessions and tries again; if there is still no room it is refused with `503 Service Unavailable` and `Retry-After: 1`. With this set, the server also remembers at most `max(session_max_count, 4096)` closed or expired sessions; the oldest beyond that are forgotten, so a request naming one gets the "never issued" answer instead of "closed" or "expired". |
| `session_max_total_bytes` | `0` (unlimited) | At most this many bytes of distinct resources held by the open sessions of an endpoint (a resource held by several sessions counts once). A start or a merge of resources into a session that would grow the total beyond it is refused with `503` and `Retry-After: 1`, after the same pruning and retry. A merge counts the bytes of the resources it replaces as released, so replacing a resource with one of the same size is never refused. |
| `hgvs_max_remote_calls_per_request` | `0` (unlimited) | One request (a whole `$batch-validate-code` included) sends at most this many distinct HGVS codes to the reference validator. The code after that fails the request with `429` and code `too-costly`. A code already decided within the request is not sent again and does not count. |
| `hgvs_max_in_flight` | `0` (unlimited) | At most this many calls to the HGVS reference validator are open at once across the server. A call waits for a free slot; the wait comes out of the call's own time (at most 5 s, and no later than the request's deadline), not in addition to it. A call that gets no slot in that time fails with `503` and code `transient`. |
| `max_too_costly_threshold` | `100000` | Upper bound on the expansion size limit of `$expand`, however it is asked for: the `X-Too-Costly-Threshold` header, a `__Too-Costly-Threshold` request parameter, or the default of 10,000 when neither is given. A larger value is lowered to the bound; an expansion over the limit is refused as before (`422`, `too-costly`). The default equals the bound the engine applies anyway, so it changes nothing. `0` sets no bound beyond the engine's. |

HGVS decisions are kept only for the request that asked for them; nothing is kept from one
request to the next.

## Prerequisite for `trust_proxy_headers`

Set `trust_proxy_headers` only when every request reaches the server through a reverse proxy
that appends the address of the client it saw to `X-Forwarded-For` (for nginx,
`proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;`), and the server is not
reachable without it. The server then trusts only the last entry, the one that proxy wrote;
earlier entries come from the client and are ignored. Without such a proxy a client can put
any address in the header and pick the per-client slot it is counted against.

## Limits that are always on

These were in place before the options above, or cannot change an answer:

- `max_request_bytes`, `max_body_memory_bytes`, `body_timeout_seconds`,
  `body_min_bytes_per_second`, `connection_idle_seconds`, `timeout_seconds` and
  `max_batch_entries`, with their documented defaults.
- JSON bodies nested deeper than `json_deep::MAX_DEPTH` are refused with `400` before they are
  parsed, on every operation including `$closure`.
- At most 64 bodies of refused requests are read to the end in the background so their
  connections can be reused; past that such a connection is closed instead.
- Regex filters on code systems loaded from packages, sent with a request or held in a
  session are compiled with the regex crate's default size limits, and regex filters on
  editions (SNOMED CT, LOINC and the like) with a 1 MiB limit; a filter pattern too large to
  compile is refused with `400`. A `reservedCodeSpace` pattern is compiled with the regex
  crate's defaults; one too large to compile reserves no codes.

## Example manifest for a server behind a reverse proxy

For a public server on a small VM (for example 2 vCPU and 6 GiB of RAM, no swap) behind a
reverse proxy that overwrites or appends `X-Forwarded-For` as described above:

```json
{
  "trace": "off",
  "max_connections": 1024,
  "max_request_bytes": 8388608,
  "max_body_memory_bytes": 67108864,
  "upload_cache_bytes": 67108864,
  "session_max_bytes": 16777216,
  "session_max_count": 1024,
  "session_max_total_bytes": 134217728,
  "hgvs_max_remote_calls_per_request": 25,
  "hgvs_max_in_flight": 8,
  "max_too_costly_threshold": 20000,
  "max_costly_per_client": 1,
  "trust_proxy_headers": true
}
```

Without such a proxy, leave `trust_proxy_headers` off; the other settings still apply, with
clients counted by their connection's address.

`"trace": "off"` keeps unauthenticated callers from asking for `_trace`, which bypasses answer
reuse and runs `EXPLAIN QUERY PLAN` for each query.

A systemd unit can bound the server's memory so the kernel reclaims page cache before it
kills the process (for example during a `SIGHUP` reload), under `[Service]`:

```ini
MemoryHigh=4600M
MemoryMax=5300M
```
