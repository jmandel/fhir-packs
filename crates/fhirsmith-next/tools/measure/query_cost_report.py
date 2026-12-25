#!/usr/bin/env python3
"""Per-kind comparison of the answers query_cost.py recorded.

Reads OUT/sample.jsonl and OUT/<server>.jsonl and writes

  OUT/kinds.tsv       one row per kind of request and server: count, median,
                      p95, max, total time, answer classes
  OUT/compare.json    every comparison in full
  OUT/generated.md    the ranked lists for the report
  OUT/rerun.ids       sample ids of kinds whose verdict rests on less than 2x

A kind is the label query_cost.py gave the pool entry plus the size of the
answer.  Rust is compared with one other server at a time, on the requests
both answered in every pass with the same answer class and the same size.
A verdict needs the per-pass medians of the two servers not to overlap;
otherwise it is a tie.
"""
import argparse
import json
import statistics
from collections import Counter, defaultdict
from pathlib import Path

REF = "rust-off"
NAMES = {"rust-off": "Rust", "js-sqlite-v2": "FHIRsmith sqlite-v2", "js-builtin": "FHIRsmith built-in", "termbox": "TermBox"}
BASES = {"rust-off": "http://127.0.0.1:50741/r4", "js-sqlite-v2": "http://127.0.0.1:19812/r4",
         "js-builtin": "http://127.0.0.1:19811/r4", "termbox": "http://127.0.0.1:7001/fhir"}


def bucket(n):
    if n is None:
        return "not counted"
    if n == 0:
        return "0"
    if n < 100:
        return "<100"
    if n < 10_000:
        return "<10k"
    if n < 100_000:
        return "<100k"
    return "≥100k"


def ms(value):
    if value is None:
        return "–"
    return f"{value:.2f}" if value < 10 else f"{value:.1f}" if value < 100 else f"{value:.0f}"


def p95(values):
    values = sorted(values)
    return values[min(len(values) - 1, int(0.95 * len(values)))]


def load(out):
    sample = {}
    for line in (out / "sample.jsonl").read_text().splitlines():
        row = json.loads(line)
        sample[row["id"]] = row
    answers = {}
    for name in NAMES:
        path = out / f"{name}.jsonl"
        if not path.exists():
            continue
        by_id = defaultdict(dict)
        for line in path.read_text().splitlines():
            row = json.loads(line)
            by_id[row["id"]][row["pass"]] = row
        answers[name] = by_id
    return sample, answers


def requested_rows(s):
    e = s["entry"]
    return e.get("count") if isinstance(e, dict) else None


def reference_size(sid, answers):
    """Members of the whole expansion: the first server that states a total, Rust first."""
    for name in (REF, "js-sqlite-v2", "termbox", "js-builtin"):
        for row in answers.get(name, {}).get(sid, {}).values():
            if row.get("total") is not None:
                return row["total"]
    return None


def full_kind(s, answers):
    sid = s["id"]
    ref = answers[REF].get(sid, {})
    first = ref.get(min(ref)) if ref else None
    if s["case"].startswith("EX"):
        size = reference_size(sid, answers)
        if size is None and first is not None and first.get("rows") == 0:
            size = 0
        return f"{s['kind']}; result {bucket(size)}"
    if first is None:
        return s["kind"]
    if first["class"] != "full" and s["case"] != "LK05":
        return f"{s['kind']}; Rust answers {first['class']}"
    return s["kind"]


def disagreement(case, a, b):
    """Why two servers' answers to one request are not the same answer, or None."""
    if a["class"] != b["class"]:
        return f"class {a['class']} vs {b['class']}"
    if a["class"] == "error":
        return None
    if a.get("total") is not None and b.get("total") is not None and a["total"] != b["total"]:
        return "total differs"
    if a.get("rows") is not None and b.get("rows") is not None and a["rows"] != b["rows"]:
        return "rows returned differ"
    for field in ("result", "outcome", "targets"):
        if a.get(field) != b.get(field) and (a.get(field) is not None or b.get(field) is not None):
            return f"{field} differs"
    return None


def curl(s, base="$BASE"):
    # The URL is double-quoted so $BASE expands; "$expand" and friends must not.
    s = dict(s, path=s["path"].replace("$", "\\$"))
    if s["method"] == "GET":
        return f"curl -s -H 'Accept: application/fhir+json' \"{base}{s['path']}\""
    body = s["body"].replace("'", "'\\''")
    return (f"curl -s -H 'Accept: application/fhir+json' -H 'Content-Type: application/fhir+json' "
            f"-d '{body}' \"{base}{s['path']}\"")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--out", required=True)
    p.add_argument("--examples", type=int, default=3)
    p.add_argument("--top", type=int, default=25)
    args = p.parse_args()
    out = Path(args.out)
    sample, answers = load(out)
    servers = [n for n in NAMES if n in answers]
    others = [n for n in servers if n != REF]
    extra_path = out / "kind_extra.json"      # written by query_cost_words.py
    extra = json.loads(extra_path.read_text()) if extra_path.exists() else {}
    kind = {sid: full_kind(s, answers) + (f"; {extra[sid]}" if sid in extra else "") for sid, s in sample.items()}
    pools = sorted({s["pool"] for s in sample.values()})
    pool_entries = {(s["case"], s["pool"]): s["pool_entries"] for s in sample.values()}

    # share of each pool that a kind stands for (from the sample weights)
    share = defaultdict(float)
    for sid, s in sample.items():
        share[(s["case"], kind[sid], s["pool"])] += s["weight"] / s["pool_entries"]

    groups = defaultdict(list)
    for sid, s in sample.items():
        groups[(s["case"], kind[sid])].append(sid)

    # ---- per kind, per server
    lines = ["case\tkind\tserver\trequests\tanswers\tmedian_ms\tp95_ms\tmax_ms\ttotal_ms\tmedian_by_pass\tclasses\t"
             + "\t".join(f"share_of_{x}_pool" for x in pools)]
    for (case, k), ids in sorted(groups.items()):
        for name in servers:
            rows = [r for sid in ids for r in answers[name].get(sid, {}).values()]
            if not rows:
                continue
            times = [r["ms"] for r in rows]
            by_pass = defaultdict(list)
            for r in rows:
                by_pass[r["pass"]].append(r["ms"])
            classes = Counter(r["class"] for r in rows)
            lines.append("\t".join([
                case, k, name, str(len({sid for sid in ids if answers[name].get(sid)})), str(len(rows)),
                ms(statistics.median(times)), ms(p95(times)), ms(max(times)), f"{sum(times):.0f}",
                " ".join(f"{n}:{ms(statistics.median(v))}" for n, v in sorted(by_pass.items())),
                " ".join(f"{c}:{n}" for c, n in sorted(classes.items())),
                *[f"{share[(case, k, x)]:.4f}" for x in pools]]))
    (out / "kinds.tsv").write_text("\n".join(lines) + "\n")

    # ---- Rust against each other server
    comparisons, differ = [], []
    for other in others:
        for (case, k), ids in sorted(groups.items()):
            agree, reasons, examples_differ = [], Counter(), []
            unanswered = 0
            for sid in ids:
                a, b = answers[REF].get(sid, {}), answers[other].get(sid, {})
                passes = sorted(set(a) & set(b))
                if not passes or len(passes) < len(a):
                    unanswered += 1
                    continue
                why = None
                for n in passes:
                    why = why or disagreement(case, a[n], b[n])
                if why:
                    reasons[why] += 1
                    if len(examples_differ) < args.examples:
                        examples_differ.append(sid)
                else:
                    agree.append((sid, passes))
            compared = len(agree) + sum(reasons.values())
            row = {"case": case, "kind": k, "other": other, "sampled": len(ids), "not_sent_to_other": unanswered,
                   "compared": compared, "agree": len(agree), "differ": dict(reasons),
                   "share": {x: round(share[(case, k, x)], 5) for x in pools}}
            if reasons:
                differ.append({**row, "examples": examples_differ})
            usable = [(sid, passes) for sid, passes in agree
                      if all(answers[REF][sid][n]["class"] != "error" for n in passes)]
            if len(usable) >= 1:
                all_passes = sorted({n for _, passes in usable for n in passes})
                med = {name: {n: statistics.median([answers[name][sid][n]["ms"] for sid, passes in usable if n in passes])
                              for n in all_passes} for name in (REF, other)}
                r_low, r_high = min(med[REF].values()), max(med[REF].values())
                o_low, o_high = min(med[other].values()), max(med[other].values())
                if r_low > o_high:
                    verdict, closest = "Rust slower", r_low / o_high
                elif r_high < o_low:
                    verdict, closest = "Rust faster", o_low / r_high
                else:
                    verdict, closest = "tie", 1.0
                # time at stake: per request, the best of its passes on each server
                best = {sid: (min(answers[REF][sid][n]["ms"] for n in passes),
                              min(answers[other][sid][n]["ms"] for n in passes)) for sid, passes in usable}
                weights = {sid: sample[sid]["weight"] for sid, _ in usable}
                total_weight = sum(weights.values())
                mean_r = sum(weights[sid] * best[sid][0] for sid in best) / total_weight
                mean_o = sum(weights[sid] * best[sid][1] for sid in best) / total_weight
                row.update({
                    "verdict": verdict, "closest_ratio": round(closest, 2), "passes": all_passes,
                    "rust_median_range": [r_low, r_high], "other_median_range": [o_low, o_high],
                    "first_pass": [med[REF][all_passes[0]], med[other][all_passes[0]]],
                    # the other server answers a repeated request several times faster than the first
                    "other_repeat_faster": med[other][all_passes[0]] > 3 * min(med[other].values()),
                    "rust_mean_best": mean_r, "other_mean_best": mean_o,
                    "rust_max": max(answers[REF][sid][n]["ms"] for sid, passes in usable for n in passes),
                    "other_max": max(answers[other][sid][n]["ms"] for sid, passes in usable for n in passes),
                    # extra milliseconds Rust spends per 1000 requests drawn from the case's pool
                    "stake_ms_per_1000": {x: round(1000 * share[(case, k, x)] * (mean_r - mean_o), 2) for x in pools},
                    "few": len(usable) < 5,
                    "examples": [sid for sid, _ in sorted(usable, key=lambda u: best[u[0]][1] - best[u[0]][0])[:args.examples]],
                })
            comparisons.append(row)
    (out / "compare.json").write_text(json.dumps({"comparisons": comparisons, "differ": differ}, indent=1, ensure_ascii=False))

    # ---- which kinds to send again
    again = set()
    for c in comparisons:
        if c.get("verdict") in ("Rust slower", "Rust faster") and c["closest_ratio"] < 2:
            again.update(groups[(c["case"], c["kind"])])
        elif c.get("verdict") == "tie" and c["rust_median_range"][0] > 1.3 * c["other_median_range"][0]:
            again.update(groups[(c["case"], c["kind"])])       # a tie that leans against Rust
    (out / "rerun.ids").write_text("\n".join(sorted(again)) + "\n")

    # ---- markdown
    def size_text(sid, name):
        rows = answers[name].get(sid, {})
        if not rows:
            return "not sent"
        r = rows[min(rows)]
        times = "/".join(ms(rows[n]["ms"]) for n in sorted(rows))
        if "rows" in r:
            total = "no total" if r.get("total") is None else f"total {r['total']}"
            return f"{times} ms ({r['class']}, {r['rows']} rows, {total})"
        detail = ", ".join(f"{f} {r[f]}" for f in ("result", "outcome") if f in r)
        return f"{times} ms ({r['class']}{', ' + detail if detail else ''})"

    def example_block(sid):
        s = sample[sid]
        text = [f"  - `{sid}` (pool entry `{json.dumps(s['entry'], ensure_ascii=False)}`)", "", "    ```", "    " + curl(s), "    ```", ""]
        text.append("    " + "; ".join(f"{NAMES[n]} {size_text(sid, n)}" for n in servers))
        return "\n".join(text)

    def range_text(pair):
        return ms(pair[0]) if ms(pair[0]) == ms(pair[1]) else f"{ms(pair[0])}–{ms(pair[1])}"

    def table(rows, other):
        text = [f"| # | Case | Kind of request | Requests compared | Rust median ms (per-pass range) | {NAMES[other]} median ms | Slower by at least | "
                + " | ".join(f"Extra Rust ms per 1000 {x} requests" for x in pools) + " | Share of pool (" + ", ".join(pools) + ") |",
                "|---|---|---|---|---|---|---|" + "---|" * (len(pools) + 1)]
        for i, c in enumerate(rows, 1):
            text.append(f"| {i} | {c['case']} | {c['kind']} | {c['agree']}{' (few)' if c['few'] else ''} | {range_text(c['rust_median_range'])} | "
                        f"{range_text(c['other_median_range'])} | {c['closest_ratio']}x | "
                        + " | ".join(f"{c['stake_ms_per_1000'][x]:.0f}" for x in pools)
                        + " | " + ", ".join(f"{100 * c['share'][x]:.2f}%" for x in pools) + " |")
        return "\n".join(text)

    md = []
    md.append("Passes recorded per server: " + "; ".join(
        f"{NAMES[n]} {sorted({p for rows in answers[n].values() for p in rows})}, {len(answers[n])} requests" for n in servers) + ".")
    md.append("")
    md.append("To run an example: `BASE` is " + ", ".join(f"`{BASES[n]}` ({NAMES[n]})" for n in servers)
              + ". Times after each example are pass 1/pass 2 (and later passes where the kind was sent again).")
    for other in others:
        slower = [c for c in comparisons if c["other"] == other and c.get("verdict") == "Rust slower"]
        ties = [c for c in comparisons if c["other"] == other and c.get("verdict") == "tie"]
        faster = [c for c in comparisons if c["other"] == other and c.get("verdict") == "Rust faster"]
        with_verdict = len(slower) + len(ties) + len(faster)
        md.append(f"\n## Rust against {NAMES[other]}\n")
        md.append(f"{with_verdict} kinds compared: Rust slower in {len(slower)}, tie in {len(ties)}, Rust faster in {len(faster)}.")
        if not slower:
            md.append("\nNo kind where Rust is slower.")
        else:
            stake = lambda c: max(c["stake_ms_per_1000"].values())
            md.append(f"\n### Slower kinds by time at stake\n\nExtra Rust ms per 1000 requests = (Rust mean − {NAMES[other]} mean, best pass of each request) × the kind's share of the case's pool × 1000.\n")
            md.append(table(sorted(slower, key=stake, reverse=True)[:args.top], other))
            md.append("\n### Slower kinds by worst ratio\n")
            md.append(table(sorted(slower, key=lambda c: c["closest_ratio"], reverse=True)[:args.top], other))
            md.append("\n### Examples\n")
            shown = []
            for c in sorted(slower, key=stake, reverse=True)[:args.top] + sorted(slower, key=lambda c: c["closest_ratio"], reverse=True)[:args.top]:
                if (c["case"], c["kind"]) in shown:
                    continue
                shown.append((c["case"], c["kind"]))
                md.append(f"- **{c['case']}: {c['kind']}** — Rust {range_text(c['rust_median_range'])} ms, {NAMES[other]} {range_text(c['other_median_range'])} ms (medians of {c['agree']} requests); slowest single request Rust {ms(c['rust_max'])} ms, {NAMES[other]} {ms(c['other_max'])} ms\n")
                for sid in c["examples"]:
                    md.append(example_block(sid))
                md.append("")
        leaning = [c for c in ties if c["rust_median_range"][0] > 1.3 * c["other_median_range"][0]]
        if leaning:
            md.append(f"\n### Ties where Rust's fastest pass is over 1.3x the other server's fastest pass (ranges overlap, so not a finding)\n")
            md.append(f"Where {NAMES[other]} answers the repeat of a request several times faster than the first send, the first-send medians are the like-for-like figures.\n")
            for c in leaning:
                md.append(f"- {c['case']}: {c['kind']} — Rust {range_text(c['rust_median_range'])} ms, {NAMES[other]} {range_text(c['other_median_range'])} ms, {c['agree']} requests; "
                          f"first send: Rust {ms(c['first_pass'][0])} ms, {NAMES[other]} {ms(c['first_pass'][1])} ms"
                          + ("; repeat much faster on " + NAMES[other] if c["other_repeat_faster"] else ""))
        md.append(f"\n### Where Rust is far ahead of {NAMES[other]} (largest ratios)\n")
        for c in sorted(faster, key=lambda c: c["closest_ratio"], reverse=True)[:12]:
            md.append(f"- {c['case']}: {c['kind']} — Rust {range_text(c['rust_median_range'])} ms, {NAMES[other]} {range_text(c['other_median_range'])} ms ({c['closest_ratio']}x at closest, {c['agree']} requests)")
        rows = [d for d in differ if d["other"] == other]
        md.append(f"\n### Kinds where {NAMES[other]} gave a different answer from Rust\n")
        if not rows:
            md.append("None in the sample.")
        else:
            md.append("These requests are left out of the timing comparison above. A kind where most requests differ has no speed verdict worth reading.\n")
            md.append("| Case | Kind of request | Compared | Differ | How (Rust vs other) | Verdict on the agreeing rest |")
            md.append("|---|---|---|---|---|---|")
            full = {(c["case"], c["kind"]): c for c in comparisons if c["other"] == other}
            for d in sorted(rows, key=lambda d: -sum(d["differ"].values())):
                c = full[(d["case"], d["kind"])]
                verdict = f"{c['verdict']} ({c['agree']} requests)" if "verdict" in c else "none agree"
                md.append(f"| {d['case']} | {d['kind']} | {d['compared']} | {sum(d['differ'].values())} | "
                          + "; ".join(f"{why}: {n}" for why, n in sorted(d["differ"].items(), key=lambda x: -x[1])) + f" | {verdict} |")
            md.append("\nExamples of differing answers (largest groups first):\n")
            for d in sorted(rows, key=lambda d: -sum(d["differ"].values()))[:12]:
                md.append(f"- **{d['case']}: {d['kind']}** ({sum(d['differ'].values())} of {d['compared']})\n")
                for sid in d["examples"][:2]:
                    md.append(example_block(sid))
                md.append("")
    (out / "generated.md").write_text("\n".join(md) + "\n")
    summary = Counter((c["other"], c.get("verdict", "no agreeing requests")) for c in comparisons)
    for key, n in sorted(summary.items()):
        print(key, n)
    print("rerun ids:", len(again))


if __name__ == "__main__":
    main()
