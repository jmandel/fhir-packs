#!/usr/bin/env python3
"""Task 56 orchestrator: 3 repeats, each server started fresh, run, stopped; order rotates per repeat.
usage: matrix.py SCRATCH FINAL.json [server ...]   (default: all six)"""
import json, os, subprocess, sys, time, select, re
S, FINAL = sys.argv[1], sys.argv[2]
HERE = os.path.dirname(os.path.abspath(__file__))
TB = os.path.expanduser("~/hobby/.agent-scratch/fhirsmith-next/runs/agenda-measure-termbox")
SERVERS = {
    "rust-off": {"start": [f"{S}/scripts/start-rust.sh", "rust-off", "19881", "off", "off"], "base": "http://127.0.0.1:19881/r4"},
    "rust-on": {"start": [f"{S}/scripts/start-rust.sh", "rust-on", "19881", "off", "on"], "base": "http://127.0.0.1:19881/r4"},
    "rust-ord": {"start": [f"{S}/scripts/start-rust.sh", "rust-ord", "19881", "on", "off"], "base": "http://127.0.0.1:19881/r4"},
    "js-builtin": {"start": [f"{S}/scripts/start-js.sh", "builtin", "19882"], "base": "http://127.0.0.1:19882/r4"},
    "js-sqlite-v2": {"start": [f"{S}/scripts/start-js.sh", "sqlite-v2", "19883"], "base": "http://127.0.0.1:19883/r4"},
    "termbox": {"base": "http://127.0.0.1:7001/fhir"},
}
names = sys.argv[3:] or list(SERVERS)


def log(*a):
    print(time.strftime("%H:%M:%S"), *a, flush=True)


def proc_mem(pid):
    d = {}
    for line in open(f"/proc/{pid}/status"):
        if line.startswith(("VmRSS", "VmHWM")):
            d[line.split(":")[0]] = int(line.split()[1]) // 1024
    return d


def tb_mem():
    out = {}
    for svc in ("termbox", "postgres"):
        cid = subprocess.run(["docker", "inspect", "-f", "{{.Id}}", f"agenda-measure-termbox-{svc}-1"],
                             capture_output=True, text=True, timeout=20).stdout.strip()
        for f in ("memory.current", "memory.peak"):
            try:
                out[f"{svc}.{f}"] = int(open(f"/sys/fs/cgroup/system.slice/docker-{cid}.scope/{f}").read()) // 2**20
            except Exception as e:
                out[f"{svc}.{f}"] = None
    return out


def start(name):
    t0 = time.time()
    if name == "termbox":
        subprocess.run(["docker", "compose", "up", "-d"], cwd=TB, check=True, timeout=120, capture_output=True)
        while time.time() - t0 < 300:
            r = subprocess.run(["curl", "-s", "-o", "/dev/null", "-w", "%{http_code}", "-m", "3", SERVERS[name]["base"] + "/metadata"],
                               capture_output=True, text=True)
            if r.stdout == "200":
                return {"startup_s": round(time.time() - t0, 1), "mem_start": tb_mem()}
            time.sleep(0.5)
        raise RuntimeError("termbox not ready")
    subprocess.run(SERVERS[name]["start"], check=True, timeout=700, capture_output=True)
    run = f"{S}/run-{name}"
    pid = int(open(f"{run}/server.pid").read())
    return {"pid": pid, "startup_s": round(float(open(f"{run}/startup-seconds").read()), 1), "mem_start": proc_mem(pid)}


def stop(name, info):
    if name == "termbox":
        subprocess.run(["docker", "compose", "stop"], cwd=TB, timeout=120, capture_output=True)
        return
    pid = info["pid"]
    cmd = open(f"/proc/{pid}/cmdline").read()
    assert "server-main" in cmd or "server.js" in cmd, cmd
    os.kill(pid, 15)
    for _ in range(60):
        if not os.path.exists(f"/proc/{pid}"):
            return
        time.sleep(0.5)
    os.kill(pid, 9)


def drive(name, outfile):
    p = subprocess.Popen(["taskset", "-c", "3-5,9-11", "python3", f"{HERE}/run.py", "timed", SERVERS[name]["base"], FINAL, outfile],
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    t0 = last = time.time()
    while True:
        r, _, _ = select.select([p.stdout], [], [], 5)
        if r:
            line = p.stdout.readline()
            if not line:
                break
            last = time.time()
            log("  ", name, line.rstrip())
        if time.time() - last > 120 or time.time() - t0 > 3600:
            p.kill()
            log("  ", name, "driver killed: silent or over an hour")
            return False
    return p.wait() == 0


os.makedirs(f"{S}/results", exist_ok=True)
for rep in range(3):
    order = names[rep % len(names):] + names[:rep % len(names)]
    for name in order:
        outfile = f"{S}/results/{name}.r{rep}.json"
        if os.path.exists(outfile):
            continue
        log("repeat", rep, "start", name, "loadavg", open("/proc/loadavg").read().split()[0])
        info = start(name)
        ok = False
        try:
            t0 = time.time()
            ok = drive(name, outfile)
            info["drive_s"] = round(time.time() - t0, 1)
            info["mem_end"] = tb_mem() if name == "termbox" else proc_mem(info["pid"])
        finally:
            stop(name, info)
        info["ok"] = ok
        json.dump(info, open(f"{S}/results/{name}.r{rep}.info.json", "w"))
        log("repeat", rep, "done", name, json.dumps(info))
log("matrix complete")
