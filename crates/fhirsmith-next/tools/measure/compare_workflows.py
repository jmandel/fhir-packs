"""Compare saved workflow runs on matched cases, seed, session count and concurrency."""

import argparse
from collections import Counter, defaultdict
import gzip
import json
from pathlib import Path
import sys

from replay_workflows import distribution


def load_run(directory):
    meta = json.loads((directory / "report.json").read_bytes())
    with gzip.open(directory / "sessions.ndjson.gz", "rt") as f:
        sessions = {}
        for line in f:
            row = json.loads(line)
            for e in row["events"]:
                e.pop("body", None)
            key = (row["id"], row["copy"])
            if key in sessions:
                raise ValueError(f"Duplicate case/copy {key} in {directory}")
            sessions[key] = row
    return meta, sessions


def match_runs(left, right, *, compare_scores=True):
    before, a = load_run(left)
    after, b = load_run(right)
    if sorted(before["inputs"].values()) != sorted(after["inputs"].values()) or a.keys() != b.keys():
        raise ValueError("The runs have different inputs or case/copy IDs")
    if compare_scores and before.get("identity_sources", {}) != after.get("identity_sources", {}):
        raise ValueError("The runs used different source editions or identity verification settings")
    for k in ["seed", "clients", "copies"]:
        if before[k] != after[k]:
            raise ValueError(f"Different {k}: {before[k]} and {after[k]}")
    return [(a[k], b[k]) for k in sorted(a)]


def request_timings(pairs):
    """Pair the HTTP inputs actually issued, independently of the answer scorer."""
    samples = defaultdict(list)
    unmatched = defaultdict(Counter)
    statuses = defaultdict(Counter)

    def events(row):
        # The fixture fingerprint fixes the scope, page, language and other step parameters.
        indexed = {}
        for e in row["events"]:
            coding = tuple(e["coding"]) if e["op"] in ("lookup", "validate") else ()
            key = (e["step"], e.get("edit_index"), e["op"], e.get("filter"), coding)
            if key in indexed:
                raise ValueError(f"Duplicate request in {row['id']}: {key}")
            indexed[key] = e
        return indexed

    for a, b in pairs:
        left, right = events(a), events(b)
        for name, own, other in (("left", left, right), ("right", right, left)):
            unmatched[name].update(own[k]["op"] for k in own.keys() - other.keys())
        for k in left.keys() & right.keys():
            x, y = left[k], right[k]
            op = x["op"]
            samples[op + "_http_ms"].append((x["http_ms"], y["http_ms"]))
            statuses[op][f"{x['status']}/{y['status']}"] += 1
            if x.get("final_edit"):
                samples["final_edit_to_page_ms"].append((x["edit_to_answer_ms"], y["edit_to_answer_ms"]))
        if left.keys() == right.keys() and not any(
            action.get("blocked") for row in (a, b) for action in row["actions"]
        ):
            samples["all_steps_issued_session_ms"].append((a["ms"], b["ms"]))
    matched = {}
    for metric, values in sorted(samples.items()):
        left_times, right_times = zip(*values)
        matched[metric] = {"left": distribution(left_times), "right": distribution(right_times)}
    return {
        "matched": matched,
        "paired_http_statuses_left_right": statuses,
        "unpaired_requests": unmatched,
    }


def typeahead_stats(rows):
    first, first_visible, final = [], [], []
    stale = edits = 0
    for row in rows:
        suggestions = [e for e in row["events"] if "edit_index" in e]
        if not suggestions:
            continue
        first.append(suggestions[0])
        visible = [e["finish_ms"] for e in suggestions if e["rows"] and not e["stale"] and not e["problems"]]
        if visible:
            first_visible.append(min(visible))
        final.extend(e["edit_to_answer_ms"] for e in suggestions if e["final_edit"])
        edits += len(suggestions)
        stale += sum(e["stale"] for e in suggestions)
    return {
        "sessions": len(first),
        "first_issued_page_nonempty": sum(bool(e["rows"]) for e in first),
        "first_visible_nonempty_from_session_start_ms": distribution(first_visible),
        "final_edit_to_page_ms": distribution(final),
        "stale_responses": stale,
        "suggestion_requests": edits,
    }


def compare(rows):
    a, b = zip(*rows)
    paired = [(x, y) for x, y in rows if x["ok"] and y["ok"]]

    # A picker can show the right concept even when its subsequent validation fails.
    def found_pages(row):
        return {
            e["step"]: e["edit_to_answer_ms"]
            for e in row["events"]
            if e.get("final_edit") and e["target_requested"] and e["rank"] is not None and not e["problems"]
        }

    found_times = [[], []]
    for left, right in rows:
        left_pages, right_pages = found_pages(left), found_pages(right)
        for step in left_pages.keys() & right_pages.keys():
            found_times[0].append(left_pages[step])
            found_times[1].append(right_pages[step])

    def side(group, successes, found):
        targets = [e for row in group for e in row["events"] if e["target_requested"]]
        return {
            "passed": sum(r["ok"] for r in group),
            "target_pages": len(targets),
            "target_found": sum(e["rank"] is not None for e in targets),
            "target_first": sum(e["rank"] == 1 for e in targets),
            "all_typeahead": typeahead_stats(group),
            "paired_target_final_edit_to_page_ms": distribution(found),
            "paired_success_typeahead": typeahead_stats(successes),
            "paired_success_session_ms": distribution(r["ms"] for r in successes),
        }

    return {
        "distinct": len({x["id"] for x in a}),
        "attempts": len(rows),
        "left": side(a, [x for x, _ in paired], found_times[0]),
        "right": side(b, [y for _, y in paired], found_times[1]),
        "only_left_completed": dict(Counter(x["id"] for x, y in rows if x["ok"] and not y["ok"])),
        "only_right_completed": dict(Counter(y["id"] for x, y in rows if y["ok"] and not x["ok"])),
    }


def report(pairs, compare_group=compare):
    groups = defaultdict(list)
    for x, y in pairs:
        groups[x["suite"] + "/" + x["kind"]].append((x, y))
    return {k: compare_group(v) for k, v in sorted(groups.items())}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("left", type=Path, help="Run folder containing report.json and sessions.ndjson.gz")
    parser.add_argument("right", type=Path)
    parser.add_argument(
        "--timings", action="store_true", help="Time matching HTTP inputs regardless of answer scores"
    )
    args = parser.parse_args()
    pairs = match_runs(args.left, args.right, compare_scores=not args.timings)
    if args.timings:
        print(json.dumps(report(pairs, request_timings), indent=2))
        return
    sources = json.loads((args.left / "report.json").read_bytes()).get("identity_sources", {})
    scope = f"against {len(sources)} source editions" if sources else "disabled"
    print(f"Code identity verification: {scope}", file=sys.stderr)
    print(json.dumps(report(pairs), indent=2))


if __name__ == "__main__":
    main()
