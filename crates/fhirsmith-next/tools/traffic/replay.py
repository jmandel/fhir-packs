"""Replay captured R3/R4/R5 calls against the offline parity-gate JS and Rust servers."""

import argparse
import concurrent.futures
import http.client
import json
import os
import sys
import threading
import time
from pathlib import Path

from local import lock, prepare, server
from recording import digest
from scenarios import (
    XmlFullUnsupported,
    call_columns,
    connect,
    load_seqs_file,
    plan,
    plan_seqs,
    prepare_call,
    row_get,
    rows,
)

BROWSER_UA_TOKENS = (
    "applewebkit",
    "gecko/",
    "chrome/",
    "firefox/",
    "safari/",
    "edg/",
    "opr/",
    "trident/",
)


def classify_ua(ua):
    u = (ua or "").strip().lower()
    if not u or u == "offline-traffic-replay":
        return "other"
    if "fhir" in u:
        return "fhir_client"
    if "mozilla/" in u and any(tok in u for tok in BROWSER_UA_TOKENS):
        return "html_browser_ua"
    return "other"


def is_challenged_response(resp_ctype, data):
    if not data or "text/html" not in (resp_ctype or "").lower():
        return False
    return (
        b"/_html-challenge/verify" in data
        or b"<title>Checking your browser" in data
    )


def build_headers(
    row,
    method,
    *,
    has_accept_col=True,
    has_ua_col=True,
    force_json=False,
    cookie=None,
):
    h = {}
    if force_json:
        h["Accept"] = "application/fhir+json"
        h["User-Agent"] = "offline-traffic-replay"
    else:
        if has_accept_col:
            acc = row_get(row, "accept")
            if acc:
                h["Accept"] = acc
        else:
            h["Accept"] = "application/fhir+json"
        ua = row_get(row, "ua") if has_ua_col else None
        h["User-Agent"] = ua or "offline-traffic-replay"
    if method == "POST":
        h["Content-Type"] = (
            "application/fhir+json"
            if method != row["method"]
            else (row_get(row, "ctype") or "application/fhir+json")
        )
    lang = row_get(row, "lang")
    if lang:
        h["Accept-Language"] = lang
    if cookie:
        h["Cookie"] = cookie
    return h


def request(c, method, path, data, headers):
    start = time.perf_counter_ns()
    try:
        c.request(method, path, body=data or None, headers=headers)
        r = c.getresponse()
        raw = r.read()
        return (
            r.status,
            raw,
            r.getheader("x-cache-id"),
            (time.perf_counter_ns() - start) / 1e6,
            None,
            r.getheader("content-type"),
            r.getheader("x-robots-tag"),
        )
    except (http.client.HTTPException, OSError, UnicodeError, ValueError) as e:
        c.close()
        return (
            0,
            b"",
            None,
            (time.perf_counter_ns() - start) / 1e6,
            type(e).__name__,
            None,
            None,
        )


def cache_id(body):
    try:
        return next(
            p["valueId"]
            for p in json.loads(body)["parameter"]
            if p["name"] == "cache-id"
        )
    except (ValueError, KeyError, StopIteration, TypeError):
        return None


def play(a, groups, port, mode, folder):
    local = threading.local()
    force_json = getattr(a, "force_json", False)
    cookie = getattr(a, "cookie", None)

    def group(g):
        if not hasattr(local, "db"):
            local.db = connect(a.index)
            local.cols = call_columns(local.db)
            local.has_accept_col = "accept" in local.cols
            local.has_ua_col = "ua" in local.cols
            local.root = Path(local.db.execute("select root from meta").fetchone()[0])
            local.http = http.client.HTTPConnection(
                "127.0.0.1", port, timeout=a.timeout
            )
        group_sid = g[0]
        cid = None
        held = {}
        sealed = [False]
        until = 0
        for row in rows(local.db, a.release, g, a.limit):
            kind = row["kind"]
            if mode != "session" and kind != "call" and mode != "full":
                continue
            reason = None
            try:
                item = prepare_call(row, local.root, mode, held, sealed)
                if item is None:
                    continue
                method, path, b, added = item
            except XmlFullUnsupported:
                reason = "unsupported-xml-full"
                method, path, b, added = row["method"], row["path"], b"", 0
            except (ValueError, TypeError, KeyError, AttributeError) as ex:
                reason = "unsupported-" + type(ex).__name__
                method, path, b, added = row["method"], row["path"], b"", 0
            h = build_headers(
                row,
                method,
                has_accept_col=local.has_accept_col,
                has_ua_col=local.has_ua_col,
                force_json=force_json,
                cookie=cookie,
            )
            if group_sid and mode == "session" and kind != "start":
                if not cid:
                    reason = "no-live-session"
                else:
                    h["X-Cache-Id"] = cid
            if len(b) > a.max_bytes:
                reason = "scenario-byte-limit"
            if reason:
                status, data, issued, ms, error, resp_ctype, x_robots = (
                    0,
                    b"",
                    None,
                    None,
                    reason,
                    None,
                    None,
                )
            else:
                status, data, issued, ms, error, resp_ctype, x_robots = request(
                    local.http, method, path, b, h
                )
            if kind == "start":
                cid = (cache_id(data) or issued) if status == 200 else None
                if not cid:
                    error = error or "start-failed"
            if kind == "end":
                cid = None
            result = dict(
                seq=row["seq"],
                sid=row["sid"],
                rid=row["id"],
                kind=kind,
                op=row["path"].split("?")[0],
                overlap=row["started"] < until,
                recorded=row["st"],
                status=status,
                ms=ms,
                error=error,
                request_bytes=len(b),
                response_bytes=len(data),
                sha=digest(b),
                extra=added,
                method=method,
                original_method=row["method"],
                response_sha=digest(data),
                accept=h.get("Accept"),
                req_ctype=h.get("Content-Type"),
                resp_ctype=resp_ctype,
                ua_kind=classify_ua(h.get("User-Agent")),
                challenged=is_challenged_response(resp_ctype, data),
                x_robots_tag=x_robots,
            )
            until = max(until, row["finished"])
            if data:
                f = folder / result["response_sha"]
                if not f.exists():
                    tmp = folder / f".{result['response_sha']}.{threading.get_ident()}"
                    with tmp.open("wb") as fp:
                        fp.write(data)
                    os.replace(tmp, f)
            yield result

    stamp = time.perf_counter()

    # Each lane writes its own log. Session order is fixed, never split over lanes.
    def lane(i):
        n = 0
        with (folder.parent / f"{folder.name}-{i}.jsonl").open("w") as out:
            for g in groups[i :: a.clients]:
                for r in group(g):
                    out.write(json.dumps(r) + "\n")
                    n += 1
        if hasattr(local, "http"):
            local.http.close()
            local.db.close()
            del local.http, local.db
        return n

    folder.mkdir()
    with concurrent.futures.ThreadPoolExecutor(a.clients) as pool:
        n = sum(pool.map(lane, range(a.clients)))
    elapsed = time.perf_counter() - stamp
    print(folder.name, n, round(elapsed, 2), "s", flush=True)
    return dict(n=n, elapsed=elapsed)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("index", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("--release", choices=["r3", "r4", "r5"], default="r4")
    p.add_argument(
        "--bounded",
        type=Path,
        help="restrict to sessions and verify job counts from bounded.txt",
    )
    p.add_argument("--sid", action="append", default=[])
    p.add_argument(
        "--sessions", type=int, default=4, help="first N mapped sessions, -1 for all"
    )
    p.add_argument("--closed", action="store_true")
    p.add_argument(
        "--limit", type=int, default=100, help="calls per session, -1 for all"
    )
    p.add_argument(
        "--standalone",
        type=int,
        default=0,
        help="also take first N unbound calls, -1 for all",
    )
    p.add_argument("--passes", type=int, default=2)
    p.add_argument(
        "--modes",
        nargs="+",
        choices=["session", "full", "bare"],
        default=["session", "full", "bare"],
    )
    p.add_argument("--clients", type=int, default=1)
    p.add_argument("--timeout", type=float, default=60)
    p.add_argument("--max-bytes", type=int, default=30 * 1024**2)
    p.add_argument("--manifest", type=Path, help="use a prebuilt Rust manifest instead of t1_manifest.py")
    p.add_argument(
        "--seqs-file",
        type=Path,
        default=None,
        help="replay exact call seqs from a JSON manifest or newline-delimited file",
    )
    p.add_argument(
        "--force-json",
        action="store_true",
        help="force Accept: application/fhir+json and generic User-Agent instead of recorded headers",
    )
    p.add_argument(
        "--cookie",
        default=None,
        help="optional Cookie header to attach to every replayed request",
    )
    p.add_argument("--fail-on-diff", action="store_true")
    a = p.parse_args()
    if (
        min(a.passes, a.clients, a.timeout, a.max_bytes) <= 0
        or a.limit == 0
        or len(set(a.modes)) != len(a.modes)
    ):
        p.error("invalid settings")
    if a.seqs_file and (a.bounded or a.sid):
        p.error("--seqs-file cannot be combined with --bounded or --sid")
    a.index = a.index.resolve()
    out = a.out.resolve()
    if a.seqs_file:
        groups = plan_seqs(a.index, load_seqs_file(a.seqs_file), rel=a.release)
    else:
        if a.bounded:
            wanted = {
                sid: int(n)
                for rel, sid, n in map(str.split, a.bounded.read_text().splitlines())
                if rel == a.release
            }
            if not wanted or not set(a.sid) <= wanted.keys():
                p.error("no matching bounded sessions")
            db = connect(a.index)
            actual = {
                r["sid"]: r["jobs"]
                for r in db.execute(
                    "select * from sessions where rel=? and starts=1 and ends=1 and missing=0",
                    (a.release,),
                )
            }
            if any(actual.get(s) != n for s, n in wanted.items()):
                p.error("session counts differ from bounded.txt")
            db.close()
            a.sid = a.sid or list(wanted)
            a.closed = True
        groups = plan(
            a.index, a.release, set(a.sid), a.sessions, a.limit, a.standalone, a.closed
        )
        if a.bounded and a.sessions > 0:
            groups = groups[: a.sessions]
    print(len(groups), "groups", flush=True)
    times = {}
    with lock():
        prepare(out, manifest=a.manifest)
        (out / "groups.json").write_text(json.dumps(groups))
        for e in ("js", "rust"):
            with server(out, a.release, e, e) as port:
                for i in range(a.passes):
                    for mode in a.modes if i % 2 == 0 else a.modes[::-1]:
                        name = f"{e}.{i + 1}.{mode}"
                        times[name] = play(a, groups, port, mode, out / name)
                        (out / "times.json").write_text(json.dumps(times, indent=2))
    from score import score

    return score(out, a.fail_on_diff)


if __name__ == "__main__":
    sys.exit(main())
