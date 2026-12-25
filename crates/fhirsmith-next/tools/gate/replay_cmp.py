#!/usr/bin/env python3
"""replay_cmp.py RS_DIR JS_DIR [--out FILE.json] [--show N] -- the recorded replay calls of two captures (DIR/candidate:
results.ndjson + responses.ndjson.gz), call by call: status and body after the sweeps' normalisation (cmp2.py: volatile
fields timestamp/identifier/id/meta/date/lastUpdated and narrative text dropped; Parameters compared by name, diagnostics
ignored, repeated names in order), plus what differs between the two servers only by where they run (the base URL's port,
uuids such as cache ids, 'in N microseconds'). Expansion order counts (the replay has no orderDefined flag). Prints counts
by aspect; --out writes one row per call {n, op, path, status, aspects}."""
import collections
import gzip
import json
import sys
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[1]
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from tx_harness.fhir_diff import (
    VOLATILE_KEYS as VOL,
    canon,
    expansion_rows as rows,
    response_aspects,
    strip_volatile as strip,
)


def load(d):
    res = {}
    with open(f"{d}/candidate/results.ndjson") as fh:
        for line in fh:
            r = json.loads(line)
            if not r.get("skip"):
                res[r["n"]] = r
    with gzip.open(f"{d}/candidate/responses.ndjson.gz", "rt") as f:
        for line in f:
            r = json.loads(line)
            if r["n"] in res:
                res[r["n"]]["body"] = r.get("body")
    return res


def aspects(a, b):
    return response_aspects(a, b, body_key="body", check_param_order=True)


if __name__ == "__main__":
    A, B = load(sys.argv[1]), load(sys.argv[2])
    out = []
    cnt = collections.Counter()
    byop = collections.Counter()
    for n in sorted(set(A) | set(B)):
        a, b = A.get(n), B.get(n)
        if a is None or b is None:
            d = ["missing"]
        else:
            d = aspects(a, b)
        r = a or b
        out.append(
            dict(
                n=n,
                op=r["op"],
                method=r["method"],
                path=r["path"],
                src=r["src"],
                st=[(a or {}).get("status"), (b or {}).get("status")],
                aspects=d,
            )
        )
        cnt[",".join(d) or "same"] += 1
        if d:
            byop[r["op"]] += 1
    print(f'calls {len(out)}; equal {cnt["same"]}; differing {len(out) - cnt["same"]}')
    for k, v in cnt.most_common():
        print(f"  {v:5} {k}")
    print("differing by operation:", dict(byop.most_common()))
    if "--out" in sys.argv:
        with open(sys.argv[sys.argv.index("--out") + 1], "w") as fh:
            json.dump(out, fh, indent=0)
