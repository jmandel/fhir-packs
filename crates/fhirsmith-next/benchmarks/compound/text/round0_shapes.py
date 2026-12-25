"""Summarize the upstream query shapes and optionally join a complete per-request branch trace."""

import argparse
import collections
import json
import re
from pathlib import Path

p = argparse.ArgumentParser()
p.add_argument("pools", type=Path, help="pinned tx-benchmark k6/pools folder")
p.add_argument("--trace", type=Path, help="optional per-request execution marker log")
args = p.parse_args()
read = lambda name: json.loads((args.pools / name).read_text())
terms = read("snomed/filter-terms.json")
multi = read("multi/multi-system-text.json")
combined = read("snomed/snomed-combined.json")
labels = {
    "http://snomed.info/sct": "SCT",
    "http://loinc.org": "LOINC",
    "http://www.nlm.nih.gov/research/umls/rxnorm": "RxNorm",
}
freq = collections.Counter
rows = {n: [] for n in ("EX03", "EX07", "EX08")}
for i, term in enumerate(terms):
    for count in (20, 100):
        rows["EX03"].append((term, count))
for row in multi:
    rows["EX07"].append((row["filter"], row["count"]))
for row in combined:
    rows["EX08"].append((row["textFilter"], row["count"]))
out = {}
for k, data in rows.items():
    out[k] = {
        "distinctWireInputs": len(data),
        "distinctTerms": len({term for term, _ in data}),
        "wordCounts": dict(freq(len(re.findall(r"\w+", term)) for term, _ in data)),
        "pageSizes": dict(freq(c for _, c in data)),
        "offset": 0,
    }
out["EX07"]["systems"] = dict(
    freq("+".join(labels[s] for s in row["systems"]) for row in multi)
)
out["EX08"]["scopeTermCombinations"] = len(
    {(r["textFilter"], json.dumps(r["include"], sort_keys=True)) for r in combined}
)
out["EX08"]["properties"] = dict(freq(r["include"][0][1]["property"] for r in combined))
out["EX08"]["twoWordTerms"] = dict(
    freq(term for term, _ in rows["EX08"] if len(re.findall(r"\w+", term)) == 2)
)
assert all(
    len(r["include"]) == 1
    and len(r["include"][0]) == 2
    and r["include"][0][0]["property"] == "concept"
    and r["include"][0][0]["op"] == "is-a"
    and r["include"][0][1]["op"] == "="
    for r in combined
)
if args.trace:
    bits = collections.defaultdict(int)
    for name, flags in re.findall(
        r"^TX055_TRACE (EX0[378]-\d+) (\d+)$", args.trace.read_text(), re.M
    ):
        bits[name] |= int(flags)
    for k, v in rows.items():
        out[k]["traceBits"] = dict(freq(bits[f"{k}-{i}"] for i in range(len(v))))
        if k == "EX08":
            assert all(
                bits[f"{k}-{i}"] == (48 if len(re.findall(r"\w+", term)) == 1 else 32)
                for i, (term, _) in enumerate(v)
            )
out["upstreamRevision"] = "78bdffa769e21ac5d654f5dad412d1becf9d7e57"
print(json.dumps(out, indent=2))
