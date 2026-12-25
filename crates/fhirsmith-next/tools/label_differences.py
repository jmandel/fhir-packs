#!/usr/bin/env python3
"""Compare a replay capture of this server with the oracle of record and with the recordings.

Oracle of record: the current JS FHIRsmith, run locally on the same edition files (--js-run,
a capture made by tools/js_oracle.py). The recorded tx.fhir.org answers are a second reference;
they are dated per build and mix server versions and editions.

Every replayed call gets one label:

  match                                  Strictly equal to JS (and to the recording where comparable).
  ours-wrong                             Differs from current JS on the same data. No further proof needed.
  recording-differs-from-current-server  Equal to current JS; both differ from the recording. Not a bug.
                                         The row carries the recording date.
  unproven                               Differs from the recording and JS could not be compared
                                         (no JSON body from JS). Counted with ours-wrong.
  data-differs                           Reserved for calls where the JS run used different data than
                                         this server (--data-differs ID=REASON). Fix the setup instead
                                         where possible.
  match-js-only                          Equal to JS; the recording has no comparable body.

Each difference also gets one kind, the first that applies, measured against JS when the label
is ours-wrong and against the recording otherwise:
  status, verdict, membership, issue code/severity, parameter names, ordering only,
  message text only, other values.
In kind_detail, "reference" is the answer named by kind_basis (js or recording).
"""

import argparse
from collections import Counter, defaultdict
import json
from datetime import date
from email.utils import parsedate_to_datetime
from pathlib import Path
from urllib.parse import urljoin

from adjudicate_publisher import adjudicate
from replay_r4_report import batch_entries, canonical, comparison_verdict, ndjson, result_flag, strict_body

LABELS = ("ours-wrong", "unproven", "recording-differs-from-current-server", "data-differs")
SNAPSHOT = date(2026, 11, 1)  # igcorpus snapshot the transcripts come from
AGES = ("0-30 days", "31-180 days", "over 180 days", "undated")
KINDS = ("status", "verdict", "membership", "issue code/severity", "parameter names",
         "ordering only", "message text only", "other values")
TEXT_KEYS = frozenset({"text", "diagnostics", "div"})
TEXT_PARAMETERS = frozenset({"message", "diagnostics"})


def key(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"))


def verdicts(body):
    if not isinstance(body, dict):
        return []
    entries = batch_entries(body)
    if entries:
        return [result_flag(e) for e in entries]
    flag = result_flag(body)
    return [flag] if isinstance(flag, bool) else []


def members(body):
    """Identities returned by an expansion or a search, as a sorted multiset."""
    out = []
    if not isinstance(body, dict):
        return out

    def rows(node):
        for row in node.get("contains", []) or []:
            if isinstance(row, dict):
                out.append(("code", row.get("system"), row.get("code")))
                rows(row)

    if body.get("resourceType") == "ValueSet" and isinstance(body.get("expansion"), dict):
        rows(body["expansion"])
    if body.get("resourceType") == "Bundle":
        for entry in body.get("entry", []) or []:
            r = entry.get("resource", {}) if isinstance(entry, dict) else {}
            out.append(("resource", r.get("resourceType"), r.get("url"), r.get("version")))
    return sorted(out, key=key)


def issues(node, out=None):
    """(severity, code, tx issue type) for every OperationOutcome issue anywhere in the body."""
    out = [] if out is None else out
    if isinstance(node, dict):
        if node.get("resourceType") == "OperationOutcome":
            for issue in node.get("issue", []) or []:
                if isinstance(issue, dict):
                    types = sorted(c.get("code") or "" for c in (issue.get("details") or {}).get("coding", []) or []
                                   if isinstance(c, dict))
                    out.append((issue.get("severity"), issue.get("code"), ",".join(types)))
        for child in node.values():
            issues(child, out)
    elif isinstance(node, list):
        for child in node:
            issues(child, out)
    return out


def parameter_names(node, out=None, path=""):
    out = [] if out is None else out
    if isinstance(node, dict):
        if isinstance(node.get("parameter"), list):
            for p in node["parameter"]:
                if isinstance(p, dict) and isinstance(p.get("name"), str):
                    out.append(path + p["name"])
                    parameter_names(p.get("resource"), out, path + p["name"] + "/")
                    for part in p.get("part", []) or []:
                        if isinstance(part, dict) and isinstance(part.get("name"), str):
                            out.append(path + p["name"] + "." + part["name"])
        if isinstance(node.get("expansion"), dict):
            parameter_names(node["expansion"], out, path + "expansion/")
    return sorted(out)


def unordered(node):
    if isinstance(node, dict):
        return {k: unordered(v) for k, v in node.items()}
    if isinstance(node, list):
        return sorted((unordered(v) for v in node), key=key)
    return node


def without_text(node):
    """Blank human-readable message strings; keep codes, severities, values and structure."""
    if isinstance(node, list):
        return [without_text(v) for v in node]
    if not isinstance(node, dict):
        return node
    out = {}
    for k, v in node.items():
        if k in TEXT_KEYS and isinstance(v, str):
            out[k] = "(text)"
        else:
            out[k] = without_text(v)
    if out.get("name") in TEXT_PARAMETERS and isinstance(out.get("valueString"), str):
        out["valueString"] = "(text)"
    return out


def differing_fields(a, b, path="", out=None):
    out = set() if out is None else out
    if len(out) > 12:
        return out
    if isinstance(a, dict) and isinstance(b, dict):
        if isinstance(a.get("parameter"), list) and isinstance(b.get("parameter"), list):
            ga, gb = defaultdict(list), defaultdict(list)
            for g, body in ((ga, a), (gb, b)):
                for p in body["parameter"]:
                    if isinstance(p, dict):
                        g[p.get("name")].append(p)
            for name in ga.keys() | gb.keys():
                if key(ga.get(name)) != key(gb.get(name)):
                    out.add(f"{path}parameter[{name}]")
            a = {k: v for k, v in a.items() if k != "parameter"}
            b = {k: v for k, v in b.items() if k != "parameter"}
        for k in a.keys() | b.keys():
            if k not in a or k not in b:
                out.add(path + k)
            elif key(a[k]) != key(b[k]):
                differing_fields(a[k], b[k], path + k + ".", out)
    elif isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        for x, y in zip(a, b):
            if key(x) != key(y):
                differing_fields(x, y, path if path.endswith("[].") else path.rstrip(".") + "[].", out)
    else:
        out.add(path.rstrip("."))
    return out


def kind_of(status, recorded, ours):
    if status[0] != status[1]:
        return "status", f"reference {status[0]}, ours {status[1]}"
    va, vb = verdicts(recorded), verdicts(ours)
    if va != vb:
        flips = Counter(f"{x}->{y}" for x, y in zip(va, vb) if x != y)
        if len(va) != len(vb):
            flips[f"entry count {len(va)}->{len(vb)}"] += 1
        return "verdict", ", ".join(f"{k} x{n}" for k, n in sorted(flips.items()))
    ma, mb = members(recorded), members(ours)
    if ma != mb:
        shared = sum((Counter(map(key, ma)) & Counter(map(key, mb))).values())
        return "membership", f"reference {len(ma)}, ours {len(mb)}, shared {shared}"
    ia, ib = sorted(issues(recorded), key=key), sorted(issues(ours), key=key)
    if ia != ib:
        only_a = list((Counter(ia) - Counter(ib)).elements())
        only_b = list((Counter(ib) - Counter(ia)).elements())
        show = lambda rows: "; ".join("/".join(str(x) for x in r if x) for r in rows[:4]) or "none"
        return "issue code/severity", f"reference only [{show(only_a)}], ours only [{show(only_b)}]"
    pa, pb = parameter_names(recorded), parameter_names(ours)
    if pa != pb:
        only_a = sorted((Counter(pa) - Counter(pb)).keys())
        only_b = sorted((Counter(pb) - Counter(pa)).keys())
        return "parameter names", f"reference only {only_a[:6]}, ours only {only_b[:6]}"
    if key(unordered(recorded)) == key(unordered(ours)):
        return "ordering only", ""
    ta, tb = without_text(recorded), without_text(ours)
    if key(ta) == key(tb):
        return "message text only", ""
    return "other values", ", ".join(sorted(differing_fields(ta, tb))[:8])


def load_run(run):
    """src id -> (status, body, target url) for a replay capture directory."""
    target = json.loads((run / "meta.json").read_text())["target"]
    bodies = {r["n"]: r["body"] for r in ndjson(run / "responses.ndjson.gz")}
    out = {}
    for c in ndjson(run / "results.ndjson"):
        if "skip" not in c:
            out[c["src"]] = (c["status"], bodies.get(c["n"]), urljoin(target, c["path"]), c["op"])
    return out


def same_answer(a, b, operation, url_a, url_b):
    """Strict comparator applied between two servers' answers to the same call."""
    if a[0] != b[0] or not isinstance(a[1], dict) or not isinstance(b[1], dict):
        return False
    verdict, _ = comparison_verdict(a[1], b[1], operation, url_a, True, (), candidate_url=url_b)
    return verdict == "match"


def recorded_date(original):
    stamp = (original.get("resp_headers") or {}).get("date")
    try:
        return parsedate_to_datetime(stamp).date() if stamp else None
    except (TypeError, ValueError):
        return None


def age_bucket(day):
    if day is None:
        return "undated"
    days = (SNAPSHOT - day).days
    return "0-30 days" if days <= 30 else "31-180 days" if days <= 180 else "over 180 days"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("run", "transcripts", "build_list"):
        ap.add_argument(name, type=Path)
    ap.add_argument("--js-run", type=Path, required=True,
                    help="Replay capture of current JS FHIRsmith on the same calls and edition files")
    ap.add_argument("--data-differs", action="append", default=[], metavar="ID=REASON",
                    help="Call whose JS answer came from different data than this server's")
    ap.add_argument("--ledger", type=Path, required=True)
    args = ap.parse_args()

    ours = load_run(args.run)
    js = load_run(args.js_run)
    data_differs = dict(item.split("=", 1) for item in args.data_differs)
    originals = {}
    for name in args.build_list.read_text().splitlines():
        if name.strip():
            for o in ndjson(args.transcripts / (name.strip().replace("/", "_") + ".ndjson.gz")):
                originals[f"{o['bid']}#{o['seq']}"] = o

    outcome = {"match": "match", "mismatch": "mismatch", "tolerated": "mismatch"}
    js_vs_recording = {r["id"]: outcome.get(r["outcome"], "not-comparable")
                       for r in adjudicate(args.js_run, args.transcripts, args.build_list)}
    rows = []
    for rec in adjudicate(args.run, args.transcripts, args.build_list):
        row = {"id": rec["id"], "n": rec["n"], "operation": rec["operation"]}
        if rec["outcome"] == "skipped":
            rows.append({**row, "label": "skipped", "reason": rec.get("reason")})
            continue
        o = originals[rec["id"]]
        mine = ours[rec["id"]]
        op = rec["operation"]
        day = recorded_date(o)
        row.update(recorded_date=day.isoformat() if day else None, recording_age=age_bucket(day),
                   status={"recorded": o["status"], "ours": mine[0]})
        vs_recording = outcome.get(rec["outcome"], "not-comparable")
        other = js.get(rec["id"])
        if other is None or not isinstance(other[1], dict) or not isinstance(mine[1], dict):
            vs_js = "not-comparable"
        else:
            vs_js = "match" if same_answer(other, mine, op, other[2], mine[2]) else "mismatch"
        if other is not None:
            row["status"]["js"] = other[0]
        row.update(vs_js=vs_js, vs_recording=vs_recording,
                   js_vs_recording=js_vs_recording.get(rec["id"], "not-comparable"))
        if rec["id"] in data_differs and (vs_js == "mismatch" or vs_recording == "mismatch"):
            label = "data-differs"
            row["proof"] = data_differs[rec["id"]]
        elif vs_js == "mismatch":
            label = "ours-wrong"
        elif vs_js == "match":
            label = {"match": "match", "mismatch": "recording-differs-from-current-server",
                     "not-comparable": "match-js-only"}[vs_recording]
        else:
            label = {"match": "match-recording-only", "mismatch": "unproven",
                     "not-comparable": "not-comparable"}[vs_recording]
        row["label"] = label
        if label in LABELS:
            if vs_js == "mismatch":
                basis, reference, url, status = "js", other[1], other[2], [other[0], mine[0]]
            else:
                basis, reference, url, status = "recording", o["resp_body"], o["url"], [o["status"], mine[0]]
            left, right = canonical(reference, op), canonical(mine[1], op)
            if not op.endswith("?search"):
                left, right = strict_body(left, op, url), strict_body(right, op, mine[2])
            kind, detail = kind_of(status, left, right)
            row.update(kind=kind, kind_basis=basis, kind_detail=detail)
            if vs_recording == "mismatch":
                # What the earlier rule-based adjudicator said about the recording difference. A claim, not a proof.
                row.update(earlier_rule_class=rec.get("class"), earlier_rule_reason=rec.get("reason"))
        rows.append(row)

    with args.ledger.open("w") as out:
        for row in rows:
            out.write(json.dumps(row, sort_keys=True, ensure_ascii=False) + "\n")

    replayed = [r for r in rows if r["label"] != "skipped"]
    print("Replayed:", len(replayed), "| skipped:", len(rows) - len(replayed))
    for name in ("vs_js", "vs_recording"):
        c = Counter(r[name] for r in replayed)
        print(f"{name}: strict match {c['match']} of {c['match'] + c['mismatch']} comparable "
              f"({c['not-comparable']} not comparable)")
    c = Counter(r["js_vs_recording"] for r in replayed)
    print(f"JS vs recording: strict match {c['match']} of {c['match'] + c['mismatch']} comparable")
    print("Labels:", dict(Counter(r["label"] for r in replayed)))
    table = defaultdict(Counter)
    for r in replayed:
        if r["label"] in LABELS:
            table[r["kind"]][r["label"]] += 1
    print("\nKind | " + " | ".join(LABELS) + " | Total")
    for kind in KINDS:
        if table[kind]:
            print(kind, *(table[kind][c] for c in LABELS), sum(table[kind].values()), sep=" | ")
    print("Total", *(sum(table[k][c] for k in table) for c in LABELS), sep=" | ")


if __name__ == "__main__":
    main()
