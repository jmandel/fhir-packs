#!/usr/bin/env python3
"""Runs the Round 0 cases against several servers on one machine with one driver.

For every server it (1) captures an oracle: a systematic sample of each pool
asked one request at a time, with a digest of every answer, and (2) runs timed
cells at a fixed number of clients, classing every response and comparing the
sampled ones with the oracle.  Raw records go to WORK/results.jsonl,
WORK/servers.jsonl and WORK/capture/; tools/measure/table.py turns them into
the published table.  See docs/measurement-rules.md.

A finished cell is never run again: rerunning the command only fills in cells
that are missing from results.jsonl.
"""
import argparse
import fcntl
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import time
from pathlib import Path
from urllib.request import urlopen

HOME = Path.home()
SCRATCH = HOME / "hobby/.agent-scratch"
UPSTREAM = SCRATCH / "fhirsmith-next/runs/healthsamurai/upstream"
K6 = SCRATCH / "fhirsmith-next/runs/healthsamurai/k6-v1.6.1-linux-amd64/k6"
LOCK = SCRATCH / "MEASURE.lock"
JS = SCRATCH / "fhirsmith-next/runs/agenda-measure-js"
TERMBOX = SCRATCH / "fhirsmith-next/runs/agenda-measure-termbox"
JEMALLOC = "/usr/lib/libjemalloc.so.2"
CASES = ["LK01", "LK02", "LK03", "LK04", "LK05", "VC01", "VC02", "VC03", "SS01", "CM01", "CM02", "FS01",
         "EX01", "EX02", "EX03", "EX04", "EX05", "EX06", "EX07", "EX08"]
HERE = Path(__file__).resolve().parent


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def get(url, timeout=5):
    with urlopen(url, timeout=timeout) as response:
        return response.read()


def wait_for(url, seconds, alive=lambda: True):
    start = time.monotonic()
    while time.monotonic() - start < seconds:
        if not alive():
            return None
        try:
            get(url, 2)
            return time.monotonic() - start
        except Exception:
            time.sleep(0.05)
    return None


def proc_memory(pid):
    """Resident and peak resident memory of a process, in MiB."""
    out = {}
    try:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith(("VmRSS:", "VmHWM:")):
                out[line.split(":")[0]] = round(int(line.split()[1]) / 1024, 1)
    except OSError:
        pass
    return {"resident_mib": out.get("VmRSS"), "peak_resident_mib": out.get("VmHWM")}


def loadavg():
    return float(Path("/proc/loadavg").read_text().split()[0])


class Rust:
    def __init__(self, args, reuse):
        self.args, self.reuse, self.name = args, reuse, f"rust-{reuse}"
        self.base = f"http://127.0.0.1:{args.rust_port}/r4"
        self.metrics = f"http://127.0.0.1:{args.rust_port}/metrics/answer-reuse"

    def start(self, work):
        run = work / "run" / self.name
        run.mkdir(parents=True, exist_ok=True)
        manifest = json.loads(Path(self.args.manifest).read_text())
        manifest["listen"] = f"127.0.0.1:{self.args.rust_port}"
        session = run / "session.sqlite"
        for stale in run.glob("session.sqlite*"):
            stale.unlink()
        manifest["session_db"] = str(session)
        (run / "manifest.json").write_text(json.dumps(manifest, indent=1))
        env = dict(os.environ, LD_PRELOAD=JEMALLOC)
        env.pop("FHIRSMITH_ANSWER_REUSE", None)
        command = ["taskset", "-c", self.args.server_cpus, self.args.rust_binary, "--manifest",
                   str(run / "manifest.json"), "--answer-reuse", self.reuse]
        self.log = open(run / "server.log", "ab")
        began = time.monotonic()
        self.proc = subprocess.Popen(command, env=env, stdout=self.log, stderr=self.log)
        ready = wait_for(self.base + "/metadata", 300, lambda: self.proc.poll() is None)
        if ready is None:
            raise RuntimeError(f"{self.name} did not start; see {run / 'server.log'}")
        return {"startup_seconds": round(time.monotonic() - began, 2), "command": command,
                "allocator": JEMALLOC, "binary_sha256": sha256(self.args.rust_binary),
                "reuse_at_start": json.loads(get(self.metrics))}

    def memory(self):
        return proc_memory(self.proc.pid)

    def reuse_counters(self):
        return json.loads(get(self.metrics))

    def stop(self):
        self.proc.send_signal(signal.SIGTERM)
        try:
            self.proc.wait(20)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        self.log.close()


class Node:
    def __init__(self, args, name, port):
        self.args, self.name, self.port = args, name, port
        self.base = f"http://127.0.0.1:{port}/r4"

    def start(self, work):
        self.run = work / "run" / self.name
        self.run.mkdir(parents=True, exist_ok=True)
        command = [str(JS / "scripts" / f"start-{self.name}.sh"), str(self.port), self.args.server_cpus, str(self.run)]
        began = time.monotonic()
        done = subprocess.run(command, capture_output=True, text=True, timeout=700)
        if done.returncode:
            raise RuntimeError(f"{self.name} did not start: {done.stdout[-400:]} {done.stderr[-400:]}")
        self.pid = int((self.run / "server.pid").read_text().strip())
        return {"startup_seconds": round(time.monotonic() - began, 2), "command": command}

    def memory(self):
        return proc_memory(self.pid)

    def reuse_counters(self):
        return None

    def stop(self):
        subprocess.run([str(JS / "scripts/stop.sh"), str(self.run / "server.pid")], capture_output=True, timeout=60)


class TermBox:
    name = "termbox"
    base = "http://127.0.0.1:7001/fhir"

    def __init__(self, args):
        self.args, self.peak = args, 0.0

    def compose(self, *words):
        return subprocess.run(["docker", "compose", *words], cwd=TERMBOX, capture_output=True, text=True, timeout=300)

    def start(self, work):
        began = time.monotonic()
        done = self.compose("up", "-d")
        if done.returncode:
            raise RuntimeError(f"termbox did not start: {done.stderr[-400:]}")
        if wait_for(self.base + "/metadata", 300) is None:
            raise RuntimeError("termbox did not answer /fhir/metadata in 300 s")
        startup = round(time.monotonic() - began, 2)
        # The server answers before its content is ready; wait for a real lookup.
        wait_for(self.base + "/CodeSystem/$lookup?system=http://snomed.info/sct&code=73211009", 300)
        return {"startup_seconds": startup, "command": ["docker", "compose", "up", "-d"],
                "ready_for_lookup_seconds": round(time.monotonic() - began, 2),
                "cpuset": "set in docker-compose.yaml; must equal --server-cpus"}

    def memory(self):
        done = subprocess.run(["docker", "stats", "--no-stream", "--format", "{{.Name}} {{.MemUsage}}"],
                              capture_output=True, text=True, timeout=60)
        total, parts = 0.0, {}
        for line in done.stdout.splitlines():
            name, used = line.split()[0], line.split()[1]
            if not name.startswith("agenda-measure-termbox"):
                continue
            number = float(re.match(r"[\d.]+", used).group())
            mib = number * 1024 if "GiB" in used else number / 1024 if "KiB" in used else number
            parts[name] = round(mib, 1)
            total += mib
        self.peak = max(self.peak, total)
        return {"resident_mib": round(total, 1), "peak_resident_mib": round(self.peak, 1), "containers": parts,
                "note": "sum of both containers from docker stats, sampled after each cell; peak is the largest sample"}

    def reuse_counters(self):
        return None

    def stop(self):
        self.compose("stop")


def prepare_k6(work, name, pools):
    """A copy of the upstream k6 scripts beside one pool set, plus the checked wrappers."""
    root = work / f"k6-{name}"
    record = {"pools": str(pools), "upstream_commit": subprocess.run(
        ["git", "-C", str(UPSTREAM), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip(), "scripts": {}}
    if not root.exists():
        root.mkdir(parents=True)
        for part in ("CM", "EX", "FS", "LK", "SS", "VC", "lib"):
            shutil.copytree(UPSTREAM / "k6" / part, root / part)
        os.symlink(pools, root / "pools")
    (root / "checked").mkdir(exist_ok=True)
    shutil.copy(HERE / "checked.js", root / "checked" / "checked.js")
    pool_of = {}
    for case in CASES:
        relative = f"{case[:2]}/{case}.js"
        if sha256(root / relative) != sha256(UPSTREAM / "k6" / relative):
            raise RuntimeError(f"{relative} differs from upstream")
        record["scripts"][relative] = sha256(root / relative)
        pool_of[case] = re.search(r"loadPool\('([^']+)'\)", (root / relative).read_text()).group(1)
        (root / "checked" / f"{case}.js").write_text(
            f"import {{ preflight }} from '../{relative}';\n"
            "import { loadPool } from '../lib/pool.js';\n"
            "import { run, options, handleSummary } from './checked.js';\n"
            "export { options, handleSummary };\n"
            f"export default run(loadPool('{pool_of[case]}'), preflight.request);\n")
    for part in ("lib/fhir.js", "lib/pool.js", "lib/config.js"):
        if sha256(root / part) != sha256(UPSTREAM / "k6" / part):
            raise RuntimeError(f"{part} differs from upstream")
    record["pool_of"] = pool_of
    record["pool_entries"] = {case: len(json.loads((Path(pools) / pool_of[case]).read_text())) for case in CASES}
    return root, record


def k6(args, root, case, base, env, flags, timeout, log):
    command = ["taskset", "-c", args.k6_cpus, str(K6), "run", "-q", "--no-usage-report", *flags,
               "-e", f"BASE_URL={base}", "-e", f"TEST_ID={case}"]
    for key, value in env.items():
        command += ["-e", f"{key}={value}"]
    command.append(f"checked/{case}.js")
    with open(log, "ab") as out:
        try:
            return subprocess.run(command, cwd=root, stdout=out, stderr=out, timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            return "timeout"


def capture(args, work, server, name, root, record):
    """Oracle for one server and pool set: sampled answers at low concurrency."""
    for case in args.cases:
        out = work / "capture" / server.name.replace("rust-off", "rust") / name
        out.mkdir(parents=True, exist_ok=True)
        lines, oracle = out / f"{case}.jsonl", out / f"{case}.oracle.json"
        if oracle.exists():
            continue
        entries = record["pool_entries"][case]
        sample = min(entries, args.sample)
        passes = 2 if case == "EX03" else 1          # the script draws the page size at random
        env = {"MODE": "capture", "STRIDE": max(1, entries // sample), "PASSES": passes}
        lines.unlink(missing_ok=True)
        with open(LOCK, "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            began = time.time()
            code = k6(args, root, case, server.base, env,
                      ["--vus", str(args.capture_clients), "--iterations", str(sample * passes),
                       "--duration", f"{args.capture_seconds}s", "--log-format", "raw", "--console-output", str(lines)],
                      args.capture_seconds + 60, work / "k6.log")
            fcntl.flock(lock, fcntl.LOCK_UN)
        digests, unstable, classes = {}, set(), {}
        for line in lines.read_text().splitlines() if lines.exists() else []:
            try:
                row = json.loads(line)
            except ValueError:
                continue
            classes[row["class"]] = classes.get(row["class"], 0) + 1
            if digests.setdefault(row["key"], row["digest"]) != row["digest"]:
                unstable.add(row["key"])
        for key in unstable:
            del digests[key]
        oracle.write_text(json.dumps(digests))
        summary = {"kind": "capture", "server": server.name, "pools": name, "case": case, "pool_entries": entries,
                   "sampled_requests": len(digests), "unstable_dropped": len(unstable), "classes": classes,
                   "clients": args.capture_clients, "k6_exit": code, "seconds": round(time.time() - began, 1)}
        with open(work / "captures.jsonl", "a") as f:
            f.write(json.dumps(summary) + "\n")
        print(json.dumps(summary), flush=True)


def delta(before, after):
    if not before or not after:
        return None
    out = {}
    for layer, now in after.items():
        was = before[layer]
        row = {k: now[k] - was[k] for k in ("hits", "misses", "stores", "evictions", "bypassed")}
        row["enabled"] = now["enabled"]
        asked = row["hits"] + row["misses"]
        row["hit_rate"] = round(row["hits"] / asked, 4) if asked else None
        out[layer] = row
    return out


def timed(args, work, server, name, root, repeat, done):
    for case in args.cases:
        cell = (server.name, name, case, repeat)
        if cell in done:
            continue
        oracle = work / "capture" / server.name.replace("rust-off", "rust").replace("rust-on", "rust") / name / f"{case}.oracle.json"
        out = work / "cells" / f"{server.name}.{name}.{case}.{repeat}.json"
        out.parent.mkdir(exist_ok=True)
        out.unlink(missing_ok=True)
        env = {"MODE": "timed", "VUS": args.clients, "OUT": str(out)}
        if oracle.exists():
            env["ORACLE"] = str(oracle)
        with open(LOCK, "a") as lock:
            waited = time.time()
            fcntl.flock(lock, fcntl.LOCK_EX)
            waited = time.time() - waited
            warm = k6(args, root, case, server.base, {k: v for k, v in env.items() if k != "OUT"},
                      ["--vus", "10", "--duration", f"{args.warm}s"], args.warm + 75, work / "k6.log")
            before, load_before, began = server.reuse_counters(), loadavg(), time.time()
            code = k6(args, root, case, server.base, env,
                      ["--vus", str(args.clients), "--duration", f"{args.seconds}s"], args.seconds + 75, work / "k6.log")
            ended, load_after, after = time.time(), loadavg(), server.reuse_counters()
            fcntl.flock(lock, fcntl.LOCK_UN)
        row = {"kind": "cell", "server": server.name, "pools": name, "case": case, "repeat": repeat,
               "clients": args.clients, "seconds": args.seconds, "warm_seconds": args.warm, "warm_exit": warm,
               "k6_exit": code, "began": began, "ended": ended, "lock_wait_seconds": round(waited, 1),
               "load_average_before": load_before, "load_average_after": load_after,
               "server_cpus": args.server_cpus, "k6_cpus": args.k6_cpus, "reuse": delta(before, after),
               "memory": server.memory(), "result": json.loads(out.read_text()) if out.exists() else None}
        with open(work / "results.jsonl", "a") as f:
            f.write(json.dumps(row) + "\n")
        r = row["result"] or {}
        print(f"{server.name:13} {name:13} {case} #{repeat} p95 {(r.get('all') or {}).get('p(95)')} "
              f"n {r.get('requests')} classes { {k: v['count'] for k, v in (r.get('classes') or {}).items() if v['count']} } "
              f"checked {r.get('digest_checked')} differed {r.get('digest_differed')} load {load_before}", flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--work", required=True)
    p.add_argument("--manifest", required=True)
    p.add_argument("--current-vsac-receipt", type=Path,
                   help="Install this validated current NLM API package in the Rust benchmark profile")
    p.add_argument("--cdcrec-1-3", type=Path,
                   help="Complete CDCREC 1.3 file from fhir.tx.support#1.0.0 for this profile")
    p.add_argument("--rust-binary", required=True)
    p.add_argument("--pools", nargs="+", required=True, help="NAME=DIRECTORY of a k6 pools tree")
    p.add_argument("--servers", default="rust-off,rust-on,js-builtin,js-sqlite-v2,termbox")
    p.add_argument("--cases", default=",".join(CASES))
    p.add_argument("--phase", default="capture,timed")
    p.add_argument("--repeats", type=int, default=3)
    p.add_argument("--clients", type=int, default=50)
    p.add_argument("--seconds", type=int, default=15)
    p.add_argument("--warm", type=int, default=3)
    p.add_argument("--sample", type=int, default=1500)
    p.add_argument("--capture-clients", type=int, default=2)
    p.add_argument("--capture-seconds", type=int, default=120)
    p.add_argument("--server-cpus", default="0-2,6-8")
    p.add_argument("--k6-cpus", default="3-5,9-11")
    p.add_argument("--rust-port", type=int, default=50731)
    p.add_argument("--label", default="provisional: other work was running on the machine")
    args = p.parse_args()
    args.cases = args.cases.split(",")
    work = Path(args.work)
    work.mkdir(parents=True, exist_ok=True)
    os.environ["TMPDIR"] = str(work / "tmp")
    (work / "tmp").mkdir(exist_ok=True)

    if args.cdcrec_1_3 and not args.current_vsac_receipt:
        p.error("--cdcrec-1-3 applies to --current-vsac-receipt")
    if args.current_vsac_receipt:
        from round0_catalog import CDCREC_13_FILE, prepare

        pools = dict(item.split("=", 1) for item in args.pools)
        published = Path(pools.get("published", UPSTREAM / "k6/pools"))
        manifest = prepare(args.manifest, args.current_vsac_receipt, published, args.cdcrec_1_3 or CDCREC_13_FILE)
        current = work / "current-vsac-manifest.json"
        current.write_text(json.dumps(manifest, indent=2) + "\n")
        args.manifest = str(current.resolve())
        if any(name.startswith("rust-") for name in args.servers.split(",")):
            # A fresh process serves the later timed cells. In particular, checking every
            # published LK03 request must not seed their GET response cache before timing.
            from check_round0_catalog import run as check_catalog

            probe = Rust(args, "off")
            with LOCK.open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                try:
                    info = probe.start(work / "catalog-preflight")
                    coverage = check_catalog(probe.base, current, published)
                    coverage["binary_sha256"] = info["binary_sha256"]
                    (work / "catalog-preflight.json").write_text(json.dumps(coverage, indent=2) + "\n")
                    if coverage["failed"]:
                        raise RuntimeError(f"Current catalog failed coverage checks; see {work / 'catalog-preflight.json'}")
                finally:
                    if getattr(probe, "proc", None) is not None:
                        probe.stop()
    roots = {}
    for item in args.pools:
        name, directory = item.split("=", 1)
        roots[name] = prepare_k6(work, name, Path(directory).resolve())
    (work / "run.json").write_text(json.dumps({
        "label": args.label, "arguments": {k: v for k, v in vars(args).items()},
        "k6": str(K6), "k6_sha256": sha256(K6), "pool_sets": {n: r for n, (_, r) in roots.items()},
        "cpu_model": next(l.split(":", 1)[1].strip() for l in Path("/proc/cpuinfo").read_text().splitlines() if l.startswith("model name")),
        "logical_cpus": os.cpu_count(), "started": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "tool_commit": subprocess.run(["git", "-C", str(HERE), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip(),
    }, indent=1, default=str))

    def make(name):
        if name.startswith("rust-"):
            return Rust(args, name[5:])
        if name == "termbox":
            return TermBox(args)
        return Node(args, name, {"js-builtin": 19801, "js-sqlite-v2": 19802}[name])

    def session(name, purpose, body):
        server = make(name)
        try:
            started = server.start(work)
        except Exception as error:
            row = {"kind": "server", "server": name, "purpose": purpose, "failed": str(error)}
            print(json.dumps(row), flush=True)
            with open(work / "servers.jsonl", "a") as f:
                f.write(json.dumps(row) + "\n")
            try:
                server.stop()
            except Exception:
                pass
            return
        row = {"kind": "server", "server": name, "purpose": purpose, **started, "memory_at_load": server.memory()}
        try:
            body(server)
        finally:
            row["memory_at_end"] = server.memory()
            if hasattr(server, "reuse_counters") and name.startswith("rust-"):
                row["reuse_at_end"] = server.reuse_counters()
            server.stop()
            with open(work / "servers.jsonl", "a") as f:
                f.write(json.dumps(row) + "\n")
            print(json.dumps({k: row[k] for k in ("server", "purpose", "startup_seconds", "memory_at_load", "memory_at_end")}), flush=True)

    names = args.servers.split(",")
    if "capture" in args.phase:
        for name in names:
            if name == "rust-on":
                continue
            session(name, "capture", lambda s: [capture(args, work, s, n, root, record) for n, (root, record) in roots.items()])
    if "timed" in args.phase:
        done = set()
        if (work / "results.jsonl").exists():
            for line in (work / "results.jsonl").read_text().splitlines():
                row = json.loads(line)
                done.add((row["server"], row["pools"], row["case"], row["repeat"]))
        for repeat in range(1, args.repeats + 1):
            for name in names:
                if all((name, n, case, repeat) in done for n in roots for case in args.cases):
                    continue
                session(name, f"timed repeat {repeat}",
                        lambda s: [timed(args, work, s, n, root, repeat, done) for n, (root, _) in roots.items()])


if __name__ == "__main__":
    main()
