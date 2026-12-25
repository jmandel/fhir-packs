#!/usr/bin/env python3
"""Task 112 driver: benchmarks/task56/run.py with the case passed to the answer summaries (lib112.py).
  run112.py oracle BASE LISTS.json OUT.json      untimed sequential capture; writes final lists + oracle answers
  run112.py timed  BASE FINAL.json OUT.json      passes A, B (1 client) and C (8 clients) per list, checked against the oracle
  run112.py answers BASE FINAL.json OUT.json     untimed sequential capture of FINAL's requests, compared with its oracle
"""
import json, sys, time, threading, queue
from lib112 import Client, op_of, summarize, klass, compare

mode, base, src, out = sys.argv[1:5]
CAP, TIMEOUT, CLIENTS = 20.0, 20.0, 8

if mode in ("oracle", "answers"):
    lists = json.load(open(src))["lists"]
    c = Client(base, 60)
    answers = mode == "answers"
    final, dropped = [], []
    for l in lists:
        t0 = time.perf_counter()
        rec = {"case": l["case"], "pool": l["pool"], "unique": l["unique"]}
        for part in ("L", "L2"):
            keep = []
            for w in l[part]:
                if time.perf_counter() - t0 > 600:
                    dropped.append({"case": l["case"], "pool": l["pool"], "part": part, "why": "oracle list cap", "wire": w})
                    continue
                if answers:
                    item, w = w, w["wire"]
                op = op_of(w["path"])
                sec, st, body = c.send(w)
                s = summarize(l["case"], op, st, body)
                if answers:
                    keep.append({"wire": w, "answer": s, "differs": compare(l["case"], op, w, item["oracle"], s),
                                 "class": item["class"], "seconds": round(sec, 4)})
                    continue
                if st is None:
                    dropped.append({"case": l["case"], "pool": l["pool"], "part": part, "why": "oracle unanswered in 60 s", "wire": w})
                    continue
                keep.append({"wire": w, "oracle": s, "class": klass(l["case"], op, s), "oracle_seconds": round(sec, 4)})
            rec[part] = keep
        final.append(rec)
        print(l["pool"], l["case"], "kept", len(rec["L"]), len(rec["L2"]), "of", len(l["L"]),
              "seconds", round(time.perf_counter() - t0, 1), flush=True)
    json.dump({"lists": final, "dropped": dropped}, open(out, "w"))
    print("dropped", len(dropped))
    sys.exit(0)


def one(c, item):
    w = item["wire"]
    op = op_of(w["path"])
    sec, st, body = c.send(w)
    s = summarize(item["case"], op, st, body)
    kinds = compare(item["case"], op, w, item["oracle"], s)
    return sec, st, kinds, s


def seq_pass(c, items):
    t0, res = time.perf_counter(), []
    for i, it in enumerate(items):
        if time.perf_counter() - t0 > CAP:
            break
        sec, st, kinds, s = one(c, it)
        res.append([i, round(sec * 1000, 3), st, kinds, s if kinds and sum(1 for r in res if r[3]) < 3 else None])
    return res, time.perf_counter() - t0


def conc_pass(items):
    q = queue.Queue()
    for i, it in enumerate(items):
        q.put((i, it))
    res, lock, t0 = [], threading.Lock(), time.perf_counter()

    def work():
        c = Client(base, TIMEOUT)
        while time.perf_counter() - t0 <= CAP:
            try:
                i, it = q.get_nowait()
            except queue.Empty:
                return
            sec, st, kinds, s = one(c, it)
            with lock:
                res.append([i, round(sec * 1000, 3), st, kinds, s if kinds and sum(1 for r in res if r[3]) < 3 else None])
    th = [threading.Thread(target=work) for _ in range(CLIENTS)]
    [t.start() for t in th]
    [t.join() for t in th]
    return sorted(res), time.perf_counter() - t0


lists = json.load(open(src))["lists"]
for l in lists:
    for it in l["L"] + l["L2"]:
        it["case"] = l["case"]
c = Client(base, TIMEOUT)
outp = []
for l in lists:
    a, ta = seq_pass(c, l["L"])
    b, tb = seq_pass(c, l["L"])
    cc, tc = conc_pass(l["L2"])
    outp.append({"case": l["case"], "pool": l["pool"], "A": a, "B": b, "C": cc,
                 "wall": {"A": round(ta, 3), "B": round(tb, 3), "C": round(tc, 3)}})
    print(l["pool"], l["case"], " ".join(f"{k}:{len(v)}/{len(l['L' if k != 'C' else 'L2'])} {t:.1f}s diff {sum(1 for r in v if r[3])}"
                                          for k, v, t in (("A", a, ta), ("B", b, tb), ("C", cc, tc))), flush=True)
json.dump({"lists": outp}, open(out, "w"))
