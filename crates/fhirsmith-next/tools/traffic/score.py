"""Compare by request identity, independently of lane completion order."""

import collections
import json
import math
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from tx_harness.fhir_diff import response_aspects


def stats(rows):
    n = len(rows)
    ms = sorted(r["ms"] for r in rows if r["ms"] is not None)

    def pct(q):
        return round(ms[math.ceil(len(ms) * q) - 1], 3) if ms else None

    return dict(
        calls=n,
        p50=pct(0.5),
        p95=pct(0.95),
        p99=pct(0.99),
        total_ms=round(sum(ms), 2),
        body_bytes=sum(r["request_bytes"] for r in rows),
        response_bytes=sum(r["response_bytes"] for r in rows),
        augmented=sum(r["extra"] > 0 for r in rows),
        converted=sum(r["method"] != r["original_method"] for r in rows),
        overlaps=sum(r["overlap"] for r in rows),
        http=collections.Counter(r["status"] for r in rows),
        unhealthy=sum(bool(r["error"]) or r["status"] >= 500 for r in rows),
        recorded_status_changes=sum(r["status"] != r["recorded"] for r in rows),
    )


def compare(a, b, left, right):
    if not a or not b:
        return ["missing"]
    if a["error"] or b["error"]:
        return ["unscored"]
    if a["status"] >= 500 or b["status"] >= 500:
        return ["server-error"]
    if a["kind"] == "start":
        return [] if a["status"] == b["status"] == 200 else ["start"]
    raw_bodies = []
    for r, folder in [(a, left), (b, right)]:
        raw = (folder / r["response_sha"]).read_bytes() if r["response_bytes"] else b""
        raw_bodies.append(raw)
        try:
            r["body"] = json.loads(raw) if raw else None
        except (ValueError, UnicodeError):
            r["body"] = None
    if a["body"] is None or b["body"] is None:
        if raw_bodies[0] or raw_bodies[1]:
            if a["status"] == b["status"] and raw_bodies[0] == raw_bodies[1]:
                return []
            return ["non-json"]
    if (a["body"] is not None and not isinstance(a["body"], dict)) or (
        b["body"] is not None and not isinstance(b["body"], dict)
    ):
        return ["not-fhir"]
    return response_aspects(
        a, b, body_key="body", check_param_order=True, recurse_bundles=True
    )


def score(out, strict=False):
    times = json.loads((out / "times.json").read_text())
    result = {"runs": {}, "comparisons": {}}
    bad = diff = False

    def load(name):
        rows = {}
        for f in out.glob(name + "-*.jsonl"):
            for line in f.open():
                r = json.loads(line)
                assert r["seq"] not in rows
                rows[r["seq"]] = r
        assert len(rows) == times[name]["n"]
        return rows

    for name in times:
        data = load(name)
        jobs = [r for r in data.values() if r["kind"] == "call"]
        control = [r for r in data.values() if r["kind"] != "call"]
        s = stats(jobs)
        bad |= (
            not jobs
            or bool(s["unhealthy"])
            or any(r["status"] != 200 or r["error"] for r in control)
        )
        result["runs"][name] = dict(
            **s,
            wall_s=times[name]["elapsed"],
            controls=stats(control),
            operations={
                k: stats([r for r in jobs if r["op"] == k])
                for k in sorted(set(r["op"] for r in jobs))
            },
        )
        print(
            name,
            len(jobs),
            s["http"],
            s["body_bytes"],
            s["p50"],
            s["p95"],
            s["total_ms"],
        )
    with (out / "differences.jsonl").open("w") as fp:
        for name in times:
            e, i, m = name.split(".")
            others = []
            if e == "js":
                others.append(f"rust.{i}.{m}")
            if m == "session":
                others.extend(f"{e}.{i}.{other}" for other in ("full", "bare"))
            if int(i) > 1:
                others.append(f"{e}.1.{m}")
            for other in others:
                if other not in times:
                    continue
                A, B = load(name), load(other)
                counts = collections.Counter()
                paired = [[], []]
                for seq in sorted(A.keys() | B.keys()):
                    a, b = A.get(seq), B.get(seq)
                    if (a or b)["kind"] != "call":
                        continue
                    tags = compare(a, b, out / name, out / other)
                    if a:
                        a.pop("body", None)
                    if b:
                        b.pop("body", None)
                    if not tags and a["status"] == b["status"] == 200:
                        paired[0].append(a["ms"])
                        paired[1].append(b["ms"])
                    if tags:
                        fp.write(
                            json.dumps(
                                dict(
                                    left=name,
                                    right=other,
                                    seq=seq,
                                    aspects=tags,
                                    a=a,
                                    b=b,
                                )
                            )
                            + "\n"
                        )
                    if e == "js" and other.startswith("rust") and tags:
                        diff = True
                    if set(tags) & {
                        "non-json",
                        "missing",
                        "not-fhir",
                        "unscored",
                        "server-error",
                    }:
                        bad = True
                    counts[",".join(tags) or "same"] += 1
                key = name + " vs " + other
                result["comparisons"][key] = dict(
                    aspects=counts,
                    paired_200=len(paired[0]),
                    paired_ms=[round(sum(x), 3) for x in paired],
                )
                print(
                    key,
                    counts.most_common(4),
                    len(paired[0]),
                    result["comparisons"][key]["paired_ms"],
                )
    (out / "summary.json").write_text(json.dumps(result, indent=2))
    return int(bad or (strict and diff))


if __name__ == "__main__":
    sys.exit(score(Path(sys.argv[1]), "--fail-on-diff" in sys.argv))
