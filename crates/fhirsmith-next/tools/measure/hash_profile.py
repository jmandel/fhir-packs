"""Profile hashing callers on a local, idle Linux R5 server with perf and LLVM.

Use --symbols on a normal release build for a flat CPU profile.
For inline hashing callers, use a release PIE built with CARGO_PROFILE_RELEASE_DEBUG=1 and
RUSTFLAGS="-C force-frame-pointers=yes". See docs/review/hashing-e78f9f5.md.
"""
import argparse
import json
import os
import re
import signal
import subprocess
import time
from collections import Counter
from contextlib import closing
from http.client import HTTPConnection
from pathlib import Path

from validation_probes import batch_cases, cases, installed_cases, post, resolution_cases, unique_upload, upload_cases


def executable(pid):
    proc = Path(f"/proc/{pid}")
    exe = (proc / "exe").resolve(strict=True)
    # Linux PIE with a zero-based first LOAD segment, as built by rustc here.
    headers = subprocess.check_output(["readelf", "-lW", exe], text=True)
    load = next(line.split() for line in headers.splitlines() if line.strip().startswith("LOAD "))
    if int(load[2], 16) or "DYN" not in headers:
        raise ValueError("expected a zero-based PIE executable")
    maps = [line.split(maxsplit=5) for line in (proc / "maps").read_text().splitlines()
            if line.endswith(" " + str(exe))]
    base = next(int(row[0].split("-")[0], 16) for row in maps if int(row[2], 16) == 0)
    start, end = next(row[0].split("-") for row in maps if "x" in row[1])
    return exe, base, int(start, 16), int(end, 16)


def record(pid, port, body, expected, requests, data, *, stacks, first_id):
    batch = isinstance(expected, list)
    operation = "batch-validate-code" if batch else "validate-code"
    with closing(HTTPConnection("127.0.0.1", port, timeout=30)) as client:
        first = post(client, body, operation)
        parts = json.loads(first)["parameter"]

        def result(params):
            return next(p["valueBoolean"] for p in params if p["name"] == "result")

        flags = [result(p["resource"]["parameter"]) for p in parts] if batch else result(parts)
        if flags != expected:
            raise ValueError("unexpected validation result")
        for _ in range(20):
            if post(client, body, operation) != first:
                raise ValueError("warmup response changed")
        cmd = ["perf", "record", "--no-buildid-cache", "-e", "cpu-clock:u", "-F", "1987",
               "-o", data, "-p", str(pid)]
        if stacks:
            cmd.extend(["--call-graph", "fp"])
        with subprocess.Popen(cmd) as perf:
            try:
                time.sleep(.25)
                if perf.poll() is not None:
                    raise RuntimeError("perf failed to attach")
                for i in range(requests):
                    request = unique_upload(body, first_id + i) if first_id is not None else body
                    if post(client, request, operation) != first:
                        raise ValueError("profile response changed")
            finally:
                perf.send_signal(signal.SIGINT)
                if perf.wait() not in (0, -signal.SIGINT):
                    raise RuntimeError("perf recording failed")


def symbolize(exe, addresses):
    # Expand inline frames once per distinct instruction address.
    if not addresses:
        return {}
    inputs = "".join(f"{addr:#x}\n" for addr in sorted(addresses))
    cmd = ["llvm-symbolizer", "--output-style=JSON", "--obj", exe]
    lines = subprocess.check_output(cmd, input=inputs, text=True).splitlines()
    return {addr: [(s["FunctionName"], s["FileName"], s["Line"])
                   for s in json.loads(line)["Symbol"]]
            for addr, line in zip(sorted(addresses), lines, strict=True)}


ROOT = str(Path(__file__).resolve().parents[2]) + "/"


def source(path):
    return path.removeprefix(ROOT)


def analyze(mapping, data):
    exe, base, start, end = mapping
    raw = subprocess.check_output(["perf", "script", "--no-inline", "-F", "ip", "-i", data],
                                  text=True)
    stacks = [[int(ip, 16) for ip in block.split()] for block in re.split(r"\n\s*\n", raw.strip())
              if block.strip()]
    # Keep the actual sample PC. Caller PCs point just past the call.
    offsets = [[pc - base - (i > 0) for i, pc in enumerate(stack) if start <= pc < end]
               for stack in stacks if start <= stack[0] < end]
    symbols = symbolize(exe, {s[0] for s in offsets})
    hashes = [s for s in offsets if any("core::hash::sip::" in fn or path.endswith("/hash/sip.rs")
                                       for fn, path, _ in symbols[s[0]])]
    if not hashes:
        raise ValueError("no SipHash samples found, check debug symbols")
    symbols.update(symbolize(exe, {pc for s in hashes for pc in s} - symbols.keys()))
    paths = Counter()
    for stack in hashes:
        frames = [(fn, source(path), line) for pc in stack for fn, path, line in symbols[pc]]
        sites = [f"{path}:{line}" for _, path, line in frames if path.startswith("src/")]
        first = next((i for i, (_, path, _) in enumerate(frames) if path.startswith("src/")), len(frames))
        lib = frames[:first]
        if any("/serde_json-" in path or fn.startswith(("serde_json::", "<serde_json::"))
               for fn, path, _ in lib):
            kind = "json"
        elif any("/indexmap-" in path for _, path, _ in lib):
            kind = "indexmap"
        elif sites:
            kind = "direct"
        else:
            kind = "other"
        paths[kind, tuple(sites[:24])] += 1
    return dict(samples=len(stacks), executable_samples=len(offsets), sip=len(hashes),
                callers=[dict(kind=k, sites=s, count=c) for (k, s), c in paths.most_common()])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pid", type=int)
    parser.add_argument("port", type=int)
    parser.add_argument("output", type=Path)
    parser.add_argument("--requests", type=int, default=8000)
    parser.add_argument("--unique", action="store_true", help="vary the CodeSystem id in upload cases")
    parser.add_argument("--symbols", action="store_true",
                        help="report all leaf symbols without collecting call stacks")
    groups = (resolution_cases, cases, batch_cases, installed_cases, upload_cases)
    workloads = {name: (body, expected) for group in groups
                 for name, body, expected in group()}
    parser.add_argument("cases", nargs="+", choices=workloads)
    args = parser.parse_args()
    if args.unique and not all(name.startswith("upload-") for name in args.cases):
        parser.error("--unique requires upload cases")
    os.environ["DEBUGINFOD_URLS"] = ""
    if not args.symbols:
        mapping = executable(args.pid)
    args.output.mkdir(parents=True, exist_ok=True)
    for case, name in enumerate(args.cases):
        data = args.output / (name + ".perf")
        record(args.pid, args.port, *workloads[name], args.requests, data,
               stacks=not args.symbols, first_id=case * args.requests if args.unique else None)
        if args.symbols:
            report = data.with_suffix(".report")
            with report.open("w") as out:
                subprocess.run(["perf", "report", "--stdio", "--sort", "symbol", "--percent-limit",
                                "0", "-n", "-i", data], stdout=out, check=True)
            data.unlink()
            print(report, flush=True)
            continue
        counts = analyze(mapping, data)
        (args.output / (name + ".json")).write_text(json.dumps(counts, indent=2) + "\n")
        data.unlink()
        total = counts["samples"]
        print(name, counts["sip"], "/", total, f"({counts['sip'] / total:.2%} of user CPU samples)")
        sites = Counter()
        for caller in counts["callers"]:
            sites[next(iter(caller["sites"]), "unknown")] += caller["count"]
        for site, count in sites.most_common(5):
            print(f"  {count / total:6.2%}  {site}", flush=True)


if __name__ == "__main__":
    main()
