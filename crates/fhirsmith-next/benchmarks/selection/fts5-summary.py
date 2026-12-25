"""Summarize a completed fts_candidates run using only the Python standard library."""

import argparse
import json
from collections import defaultdict
from math import ceil, floor
from statistics import median


def percentile(values, fraction):
    ordered = sorted(values)
    index = (len(ordered) - 1) * fraction
    return ordered[floor(index)] + (index % 1) * (ordered[ceil(index)] - ordered[floor(index)])


def display(timings, terms_file):
    with open(terms_file, encoding="utf-8") as source:
        terms = sorted(set(json.load(source)))
    published = defaultdict(list)
    cells = defaultdict(list)
    pilots = {}
    with open(timings, encoding="utf-8") as records:
        for line in records:
            row = json.loads(line)
            if "published_term" in row:
                published[row["published_term"], row["mode"]].append(row["us"])
            if "pilot" in row:
                pilots[row["scope"], row["pilot"]] = row
            if "sample" in row:
                cells[row["scope"], row["sample"], row["mode"]].append(row["us"])

    modes = ("native_adaptive", "fts_text", "fts_trim")
    if not terms or any(len(published[term, mode]) != 5 for term in terms for mode in modes):
        raise ValueError("Expected five comparisons for every input term and published strategy")
    per_mode = {mode: [median(published[t, mode]) for t in terms] for mode in modes}
    per_mode["best_fts_in_hindsight"] = list(map(min, zip(per_mode["fts_text"], per_mode["fts_trim"])))

    print(f"Per-term medians over {len(terms)} distinct published terms, in microseconds")
    print("strategy,median_term_us,p95_term_us,max_term_us")
    for mode, values in per_mode.items():
        print(f"{mode},{median(values):.1f},{percentile(values, .95):.1f},{max(values):.1f}")
    fts_wins = sum(
        fts < native for fts, native in zip(per_mode["best_fts_in_hindsight"], per_mode["native_adaptive"])
    )
    print(f"FTS faster on {fts_wins}/{len(terms)} terms with per-term strategy selection in hindsight.")

    print("\nscope,term,candidate_ids,native_median_us,fts_median_us,fts_plan")
    for (scope, term), pilot in sorted(pilots.items()):
        native = cells[scope, term, "native_adaptive"]
        fts = cells[scope, term, pilot["fts"]]
        if len(native) != 21 or len(fts) != 21:
            raise ValueError(f"Incomplete timed cell for {scope} / {term}")
        print(f"{scope or 'all'},{term},{pilot['hits']},{median(native):.1f},{median(fts):.1f},{pilot['fts']}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("timings", help="NDJSON written by fts_candidates")
    parser.add_argument("terms", help="Original EX03 JSON array used by this run")
    args = parser.parse_args()
    display(args.timings, args.terms)
