"""Summarize paired workload timing, independent source work and normalized field checks."""

import collections, csv, os, gzip, hashlib, json, math, statistics
from pathlib import Path

r = Path(os.environ["TX055_TEXT_OUT"]).resolve()
o = json.loads((r / "oracle.json").read_text())
cases = {
    row[0]: row
    for row in json.loads((Path(__file__).resolve().parent / "cases.json").read_text())
}


def read(k):
    rows = []
    for p in sorted(r.glob(k + "-*-*/rows.json")):
        rows += json.loads(p.read_text())
    return rows


def pct(a, p):
    return sorted(a)[max(0, math.ceil(p * len(a)) - 1)]


def stat(a):
    return dict(
        n=len(a),
        p50=round(statistics.median(a), 3),
        p95=round(pct(a, 0.95), 3),
        max=round(max(a), 3),
    )


def group(label):
    c = cases[label]
    v = o[label]
    if len(c) > 6:
        return "multi-system"
    if " " in c[1]:
        return "multi-word"
    if v["globalRanked"] < 100 or not v["codes"] or c[1].isdigit():
        return "rare-negative-numeric"
    if len(v["codes"]) / v["globalRanked"] < 0.15:
        return "selective-single"
    return "broad-single"


timed = read("run")
verified = read("verify")
allrows = timed + verified


def compare(rows):
    ix = collections.defaultdict(dict)
    for e in rows:
        k = (e["id"], e["rep"], e["release"], e["phase"], e["window"], e["index"])
        ix[k][e["arm"]] = e["sha256"]
    return {
        "triples": len(ix),
        "different": [
            k for k, x in ix.items() if len(x) != 3 or len(set(x.values())) != 1
        ],
    }


summary = {
    "timed": compare(timed),
    "verify": compare(verified),
    "summaries": {},
    "perQuery": {},
    "processFirst": [],
    "peakKiB": {},
}
metrics = collections.defaultdict(list)
perq = collections.defaultdict(list)
for row in timed:
    arm = row["arm"]
    id = row["id"]
    phase = row["phase"]
    win = row["window"]
    ms = row["ms"]
    grp = group(id)
    for key in [
        ("all", phase, "all"),
        ("all", phase, win),
        (grp, phase, "all"),
        (grp, phase, win),
    ]:
        metrics[(*key, arm)].append(ms)
    perq[(id, phase, win, arm)].append(ms)
    if row["index"] == 0:
        summary["processFirst"].append(
            dict(arm=arm, rep=row["rep"], id=id, window=win, ms=ms)
        )
for key, ms in metrics.items():
    summary["summaries"]["/".join(key)] = stat(ms)
for key, ms in perq.items():
    summary["perQuery"]["/".join(key)] = stat(ms)
for p in sorted(r.glob("run-*-*/peak.txt")):
    summary["peakKiB"][p.parent.name] = int(p.read_text().split()[1])
(r / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
with gzip.open(r / "requests.ndjson.gz", "wt") as f:
    for item in allrows:
        f.write(json.dumps(item) + "\n")
with (r / "case-work.csv").open("w") as handle:
    writer = csv.writer(handle)
    keys = [
        "globalRanked",
        "structural",
        "globalPostingIds",
        "localPostingIds",
        "cutoff",
        "globalRefined",
        "localRefined",
        "globalTermsScored",
        "localTermsScored",
    ]
    writer.writerow(
        [
            "case",
            "group",
            "term",
            "lang",
            "filter",
            "system2",
            "sctReturned",
            "loincReturned",
            *keys,
        ]
    )
    for id, c in cases.items():
        x = o[id]
        writer.writerow(
            [
                id,
                group(id),
                c[1],
                c[2],
                " ".join(c[3:6]),
                "LOINC CHEM" if len(c) > 6 else "",
                len(x["codes"]),
                len(x.get("loincCodes", [])),
                *[x[k] for k in keys],
            ]
        )
print("verified", summary["verify"], "timed", summary["timed"])
for group in [
    "all",
    "selective-single",
    "broad-single",
    "multi-word",
    "multi-system",
    "rare-negative-numeric",
]:
    for ph, wi in [
        ("unseen", "all"),
        ("unseen", "count"),
        ("unseen", "first"),
        ("unseen", "deep"),
        ("after-first", "second"),
        ("repeat", "all"),
    ]:
        print(
            group,
            ph,
            wi,
            *(
                summary["summaries"].get("/".join((group, ph, wi, arm)), {})
                for arm in ["baseline", "global", "prototype"]
            )
        )
