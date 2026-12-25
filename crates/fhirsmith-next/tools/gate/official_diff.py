#!/usr/bin/env python3
"""usage: official_diff.py BASE_DIR NEW_DIR -- per-test result changes between two official runs (report.json per release)"""
import json, sys, collections
from pathlib import Path
for rel in ("r4", "r5"):
    a = {t["name"]: t.get("result", t.get("action", [{}])[0].get("operation", {}).get("result")) for t in json.load(open(Path(sys.argv[1]) / f"official-{rel}/report.json"))["test"]}
    b = {t["name"]: t.get("result", t.get("action", [{}])[0].get("operation", {}).get("result")) for t in json.load(open(Path(sys.argv[2]) / f"official-{rel}/report.json"))["test"]}
    print(rel, "base", collections.Counter(a.values()), "new", collections.Counter(b.values()))
    for n in sorted(set(a) | set(b)):
        if a.get(n) != b.get(n):
            print("  ", n, a.get(n), "->", b.get(n))
