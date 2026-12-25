#!/usr/bin/env python3
"""Task 112 orchestrator (benchmarks/task68/matrix.py with the task 112 driver and servers).
usage: matrix.py SCRATCH OUT FINAL.json SERVER...
  SCRATCH  task 112 scratch dir (run dirs are written here)
  OUT      results dir; skips a server/repeat whose result file exists
  FINAL    lists with oracle answers (run112.py oracle)
  SERVER   rust:<name>:<binary>:manifest=PATH[:order=on]  |  js-main[@CAT]  |  js-405[@CAT]
           (CAT: catalog dir under SCRATCH for scripts/start-js.sh, default catA)
Three repeats (REPEATS); each server is started fresh, driven, stopped; the order rotates by one each repeat.
Server on CPUs 0-2,6-8, driver on 3-5,9-11, as in task 56. Rust runs with --answer-reuse off.
Before each start the load average and the five busiest processes are recorded."""
import json, os, subprocess, sys, time
S, OUT, FINAL = sys.argv[1], sys.argv[2], sys.argv[3]
HERE = os.path.dirname(os.path.abspath(__file__))
REPEATS = int(os.environ.get("REPEATS", "3"))
PORTS = {"rust": 20121, "js-main": 20122, "js-405": 20123}
os.makedirs(OUT, exist_ok=True)
lists = f"{OUT}/lists.json"
if not os.path.exists(lists):
    json.dump({"lists": json.load(open(FINAL))["lists"]}, open(lists, "w"))


def log(*a):
    print(time.strftime("%H:%M:%S"), *a, flush=True)


def mem(pid):
    d = {}
    for line in open(f"/proc/{pid}/status"):
        if line.startswith(("VmRSS", "VmHWM", "RssAnon", "RssFile")):
            d[line.split(":")[0]] = int(line.split()[1]) // 1024
    return d


def ready(base, pid, seconds):
    t0 = time.time()
    while time.time() - t0 < seconds:
        r = subprocess.run(["curl", "-s", "-o", "/dev/null", "-w", "%{http_code}", "-m", "3", base + "/metadata"],
                           capture_output=True, text=True)
        if r.stdout == "200":
            return time.time() - t0
        if not os.path.exists(f"/proc/{pid}"):
            raise RuntimeError("server exited during start")
        time.sleep(0.05)
    raise RuntimeError("server not ready")


def start(spec):
    kind = spec.split(":")[0].split("@")[0]
    port = PORTS[kind]
    base = f"http://127.0.0.1:{port}/r4"
    if subprocess.run(f"ss -ltn | awk '{{print $4}}' | grep -q ':{port}$'", shell=True).returncode == 0:
        raise RuntimeError(f"port {port} in use")
    if kind == "rust":
        _, name, binary, *opt = spec.split(":")
        run = f"{S}/run-{name}"
        os.makedirs(run, exist_ok=True)
        for f in os.listdir(run):
            if f.startswith("session.sqlite"):
                os.remove(f"{run}/{f}")
        manifest = next(o[len("manifest="):] for o in opt if o.startswith("manifest="))
        m = json.load(open(manifest))
        m["listen"], m["session_db"] = f"127.0.0.1:{port}", f"{run}/session.sqlite"
        json.dump(m, open(f"{run}/manifest.json", "w"), indent=1)
        env = dict(os.environ, FHIRSMITH_EXPANSION_ORDER="on" if "order=on" in opt else "off", TMPDIR=f"{S}/tmp")
        os.makedirs(f"{S}/tmp", exist_ok=True)
        t0 = time.time()
        p = subprocess.Popen(["taskset", "-c", "0-2,6-8", binary, "--manifest", f"{run}/manifest.json", "--answer-reuse", "off"],
                             stdout=open(f"{run}/server.log", "w"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                             env=env, start_new_session=True)
        ready(base, p.pid, 180)
        return {"pid": p.pid, "base": base, "startup_s": round(time.time() - t0, 2), "mem_start": mem(p.pid), "match": binary}
    cat = spec.split("@")[1] if "@" in spec else "catA"
    run = f"{S}/run-{kind}-{cat}"
    subprocess.run(["rm", "-rf", run], check=True)
    subprocess.run([f"{S}/scripts/start-js.sh", kind[3:], str(port), run, cat], check=True, timeout=1500, capture_output=True)
    pid = int(open(f"{run}/server.pid").read())
    return {"pid": pid, "base": base, "startup_s": round(float(open(f"{run}/startup-seconds").read()), 1),
            "mem_start": mem(pid), "match": "server.js"}


def stop(info):
    pid = info["pid"]
    if not os.path.exists(f"/proc/{pid}"):
        return
    cmd = open(f"/proc/{pid}/cmdline").read()
    assert info["match"] in cmd, cmd
    os.killpg(pid, 15)
    for _ in range(60):
        if not os.path.exists(f"/proc/{pid}"):
            return
        time.sleep(0.25)
    os.killpg(pid, 9)


def name_of(spec):
    return spec.split(":")[1] if spec.startswith("rust:") else spec.replace("@", "-")


specs = sys.argv[4:]
for rep in range(REPEATS):
    order = specs[rep % len(specs):] + specs[:rep % len(specs)]
    for spec in order:
        name = name_of(spec)
        outfile = f"{OUT}/{name}.r{rep}.json"
        if os.path.exists(outfile):
            continue
        load = open("/proc/loadavg").read().split()[0]
        busy = subprocess.run("ps -eo pcpu,etime,comm --sort=-pcpu | head -6", shell=True, capture_output=True, text=True).stdout
        info = start(spec)
        try:
            t0 = time.time()
            r = subprocess.run(["taskset", "-c", "3-5,9-11", "python3", f"{HERE}/run112.py", "timed", info["base"], lists, outfile + ".tmp"],
                               capture_output=True, text=True, timeout=1800)
            info["drive_s"] = round(time.time() - t0, 1)
            info["mem_end"] = mem(info["pid"])
            info["ok"] = r.returncode == 0
            if not info["ok"]:
                log(name, "driver failed", r.stdout[-500:], r.stderr[-500:])
        finally:
            stop(info)
        info["loadavg_before"] = load
        info["busy_before"] = busy
        if info.get("ok"):
            os.rename(outfile + ".tmp", outfile)
        json.dump(info, open(f"{OUT}/{name}.r{rep}.info.json", "w"))
        log("repeat", rep, name, json.dumps(info))
log("matrix complete")
