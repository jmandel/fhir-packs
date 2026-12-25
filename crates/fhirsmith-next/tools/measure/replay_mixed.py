"""Replay a fixed mixed HTTP workload. Score the saved bodies after timing completes."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import gzip
import http.client
import json
from pathlib import Path
import random
import threading
from time import perf_counter_ns
from urllib.parse import urlsplit


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("requests", type=Path, help="JSON array with id, case, method, path and optional JSON body")
    parser.add_argument("base", help="HTTP endpoint, e.g. http://127.0.0.1:8000/r4")
    parser.add_argument("out", type=Path)
    parser.add_argument("--clients", type=int, default=50)
    parser.add_argument("--copies", type=int, default=6)
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args()
    base = urlsplit(args.base.rstrip("/"))
    if base.scheme != "http" or args.clients <= 0 or args.copies <= 0:
        parser.error("Use HTTP and positive client and copy counts.")
    requests = json.loads(args.requests.read_bytes())
    jobs = [(r, json.dumps(r["body"], separators=(",", ":"), ensure_ascii=False).encode()
             if r.get("body") is not None else None) for r in requests] * args.copies
    random.Random(args.seed).shuffle(jobs)
    local = threading.local()
    headers = {"Content-Type": "application/fhir+json", "Accept": "application/fhir+json"}
    args.out.mkdir(parents=True, exist_ok=False)

    def send(job):
        req, body = job
        if getattr(local, "conn", None) is None:
            local.conn = http.client.HTTPConnection(base.hostname, base.port, timeout=90)
        start = perf_counter_ns()
        status, raw, error = 0, b"", None
        try:
            local.conn.request(req["method"], base.path + req["path"], body=body, headers=headers)
            res = local.conn.getresponse()
            status, raw = res.status, res.read()
        except (OSError, http.client.HTTPException) as exc:
            local.conn.close()
            local.conn = None
            error = repr(exc)
        return (perf_counter_ns() - start) / 1e6, status, raw, error

    start = perf_counter_ns()
    with ThreadPoolExecutor(max_workers=args.clients) as pool:
        observed = list(pool.map(send, jobs))
    seconds = (perf_counter_ns() - start) / 1e9
    with gzip.open(args.out / "responses.ndjson.gz", "wt", compresslevel=2) as out:
        for (req, _), (ms, status, raw, error) in zip(jobs, observed):
            try:
                body = json.loads(raw)
            except (ValueError, UnicodeError):
                body = raw.decode(errors="replace")
            print(json.dumps(dict(id=req["id"], case=req["case"], ms=ms, status=status,
                                  body=body, error=error), separators=(",", ":")), file=out)
    (args.out / "run.json").write_text(json.dumps(dict(base=args.base.rstrip("/"), clients=args.clients,
        copies=args.copies, seed=args.seed, requests=len(jobs), seconds=seconds), indent=2) + "\n")


if __name__ == "__main__":
    main()
