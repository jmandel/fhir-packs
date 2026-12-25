"""Write the shareable result counts and hashes without embedding edition rows or local paths."""

import hashlib
import json
import math
import os
import statistics
from pathlib import Path

out = Path(os.environ["TX055_TEXT_OUT"])
cases = json.loads((Path(__file__).parent / "cases.json").read_text())
refs = json.loads((out / "oracle.json").read_text())
summary = json.loads((out / "summary.json").read_text())
arms = ["baseline", "global", "prototype"]


def digest(value):
    encoded = json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()
    return hashlib.sha256(encoded).hexdigest()


def distribution(values):
    return (
        [
            round(statistics.median(values), 3),
            round(sorted(values)[math.ceil(0.95 * len(values)) - 1], 3),
        ]
        if values
        else []
    )


def read(kind):
    return [
        row
        for path in sorted(out.glob(kind + "-*-*/rows.json"))
        for row in json.loads(path.read_text())
    ]


timed = read("run")
verified = read("verify")
complete = len(cases) * 3 * 6 * len(arms)
assert len(timed) == complete and len(verified) == len(cases) * 5 * len(arms)
assert not summary["verify"]["different"] and not summary["timed"]["different"]
phases = [
    ("unseen", "all"),
    ("unseen", "count"),
    ("unseen", "first"),
    ("unseen", "deep"),
    ("after-first", "second"),
    ("repeat", "count"),
    ("repeat", "first"),
    ("repeat", "second"),
    ("repeat", "deep"),
]
groups = [
    "all",
    "selective-single",
    "broad-single",
    "rare-negative-numeric",
    "multi-word",
    "multi-system",
]
report = {
    "fixtureCount": len(cases),
    "sourceCommit": "64d98f7",
    "referenceJSCommit": "32e35f4d7aac726148d812155359467cd7d6c48b",
    "editions": [
        "SNOMED International 20260701 with text-match/1",
        "LOINC 2.83 with text-match/1",
    ],
    "units": "milliseconds",
    "armOrder": arms,
    "distributionOrder": [
        "observationsPerArm",
        "baselineP50",
        "baselineP95",
        "globalP50",
        "globalP95",
        "prototypeP50",
        "prototypeP95",
    ],
    "trial": "3 fresh processes per arm, warm OS cache, single sequential client, 2 workers, same four logical CPU IDs in each process",
    "pairedStatusAndOrderedResponse": {
        "timedThreeWayMatches": summary["timed"]["triples"],
        "verificationThreeWayMatches": summary["verify"]["triples"],
    },
    "distributions": {},
    "cases": {},
}
for group in groups:
    for phase, window in phases:
        stats = [
            summary["summaries"].get("/".join([group, phase, window, arm]))
            for arm in arms
        ]
        if all(stats):
            report["distributions"]["/".join([group, phase, window])] = [
                stats[0]["n"],
                *[n for entry in stats for n in (entry["p50"], entry["p95"])],
            ]
language_controls = {case[0] for case in cases if case[2].split("-")[0] == "fr"}
for phase, window in phases:
    subset = [
        row
        for row in timed
        if row["id"] not in language_controls
        and row["phase"] == phase
        and (window == "all" or row["window"] == window)
    ]
    values = [[row["ms"] for row in subset if row["arm"] == arm] for arm in arms]
    report["distributions"][
        "/".join(["without-french-discovery-controls", phase, window])
    ] = [len(values[0]), *[x for arm in values for x in distribution(arm)]]
for case in cases:
    label = case[0]
    ref = refs[label]
    ordered = [["http://snomed.info/sct", code] for code in ref["codes"]]
    loinc = [["http://loinc.org", code] for code in ref.get("loincCodes", [])]
    ordered = (
        loinc + ordered if ref.get("loincPosition") == "first" else ordered + loinc
    )
    matched = {
        k: v
        for k, v in ref.items()
        if k not in ("codes", "loincCodes", "loincPosition")
    }
    matched.update(
        orderedCount=len(ordered),
        orderedIdentitySHA256=digest(ordered),
        loincCount=len(loinc),
    )
    subset = [row for row in timed if row["id"] == label]
    for phase, window in phases:
        selected = [
            [
                row["ms"]
                for row in subset
                if row["arm"] == arm
                and row["phase"] == phase
                and (window == "all" or row["window"] == window)
            ]
            for arm in arms
        ]
        if window == "all" or phase == "repeat" or phase == "after-first":
            matched[phase + "/" + window] = [distribution(x) for x in selected]
        else:
            matched[phase + "/" + window] = [
                round(x[0], 3) if x else None for x in selected
            ]
    report["cases"][label] = matched
report["processFirst"] = summary["processFirst"]
report["peakRSSKiB"] = summary["peakKiB"]
report["completeOrderedIdentitiesAcrossCases"] = sum(
    c["orderedCount"] for c in report["cases"].values()
)
report["resultsDigest"] = digest(
    sorted(
        (r["id"], r["release"], r["window"], r["sha256"])
        for r in verified
        if r["arm"] == "baseline"
    )
)
(out / "aggregate.json").write_text(json.dumps(report, indent=1) + "\n")
