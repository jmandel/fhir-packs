#!/usr/bin/env python3
"""Write STATUS.md and benchmarks/status/ from one run directory made by tools/run_status.sh.

    tools/status_report.py <run-dir>

No count in STATUS.md is typed by hand. Each comes from a file in the run directory, and the
files the counts are read from are copied (compressed) to benchmarks/status/.
"""
import argparse
from collections import Counter, defaultdict
import gzip
import json
from pathlib import Path
import re
import shutil

ROOT = Path(__file__).resolve().parents[1]
TESTS = Path.home() / ".fhir/packages/hl7.fhir.uv.tx-ecosystem#current/package"
LABELS = ("ours-wrong", "unproven", "recording-differs-from-current-server", "data-differs")
KINDS = ("status", "verdict", "membership", "issue code/severity", "parameter names",
         "ordering only", "message text only", "other values")
AGES = ("0-30 days", "31-180 days", "over 180 days", "undated")
RELEASES = ("r4", "r5")


def table(header, rows):
    out = ["| " + " | ".join(header) + " |", "|" + "|".join("---" for _ in header) + "|"]
    out += ["| " + " | ".join(str(c) for c in row) + " |" for row in rows]
    return "\n".join(out)


def ledger(run, release):
    path = run / f"publisher-{release}/labels.jsonl"
    return [json.loads(line) for line in path.open()]


def replay_section(run, out):
    lines = []
    setups = {r: json.loads((run / f"js-{r}/setup.json").read_text()) for r in RELEASES}
    js = setups["r4"]
    ledgers = {r: ledger(run, r) for r in RELEASES}
    lines.append(
        "Each recorded Publisher call is sent to this server and to the current JS FHIRsmith, both "
        "loading the same editions (the files are listed below). The JS answer is the oracle of record. The recorded "
        "tx.fhir.org answer is a second reference: recordings are dated per build, so they mix "
        "server versions and editions. \"Strict match\" means equal under the comparator in "
        "`tools/replay_r4_report.py` with no tolerances.\n")
    rows = []
    for r in RELEASES:
        rep = [x for x in ledgers[r] if x["label"] != "skipped"]
        c, d = Counter(x["vs_js"] for x in rep), Counter(x["vs_recording"] for x in rep)
        builds = len((run / f"publisher-{r}/builds.txt").read_text().split())
        rows.append((r.upper(), builds, len(ledgers[r]), len(ledgers[r]) - len(rep), len(rep),
                     f"**{c['match']} of {c['match'] + c['mismatch']}**",
                     c["not-comparable"], f"{d['match']} of {d['match'] + d['mismatch']}", d["not-comparable"]))
    lines.append(table(("Release", "Builds", "Recorded calls", "Not replayable", "Replayed",
                        "(a) Strict match vs current JS", "JS not comparable",
                        "(b) Strict match vs recording", "Recording not comparable"), rows))
    lines.append("\n\"Not replayable\" calls are skipped by the replay harness (the reason for each is in the "
                 "ledger). \"Not comparable\" means one side has no JSON body to compare.\n")

    lines.append("### Matches against recordings, by recording age\n")
    lines.append("Age is counted back from the corpus snapshot date, 2026-11-01, using the `Date` response "
                 "header of each recorded call. The last column is the JS server's own agreement with the "
                 "recordings and is the sanity check on the JS setup.\n")
    rows = []
    for r in RELEASES:
        rep = [x for x in ledgers[r] if x["label"] != "skipped"]
        for age in AGES:
            sel = [x for x in rep if x["recording_age"] == age]
            if not sel:
                continue
            days = sorted(x["recorded_date"] for x in sel if x["recorded_date"])
            span = f"{days[0]} to {days[-1]}" if days else "no Date header"
            a, b = Counter(x["vs_recording"] for x in sel), Counter(x["js_vs_recording"] for x in sel)
            j = Counter(x["vs_js"] for x in sel)
            rows.append((r.upper(), age, span, len({x["id"].split("#")[0] for x in sel}), len(sel),
                         f"{j['match']} of {j['match'] + j['mismatch']}",
                         f"{a['match']} of {a['match'] + a['mismatch']}",
                         f"{b['match']} of {b['match'] + b['mismatch']}"))
    lines.append(table(("Release", "Recording age", "Recorded dates", "Builds", "Replayed", "Rust vs current JS",
                        "Rust vs recording", "JS vs recording"), rows))

    lines.append("\n### By operation\n")
    rows = []
    for r in RELEASES:
        ops = defaultdict(list)
        for x in ledgers[r]:
            if x["label"] != "skipped":
                ops[x["operation"]].append(x)
        for op, sel in sorted(ops.items(), key=lambda kv: -len(kv[1])):
            j, a = Counter(x["vs_js"] for x in sel), Counter(x["vs_recording"] for x in sel)
            rows.append((r.upper(), f"`{op}`", len(sel), f"{j['match']} of {j['match'] + j['mismatch']}",
                         f"{a['match']} of {a['match'] + a['mismatch']}"))
    lines.append(table(("Release", "Operation", "Replayed", "Strict match vs current JS",
                        "Strict match vs recording"), rows))

    lines.append("\n### Calls that do not match, by label and kind\n")
    lines.append(
        "Every replayed call that differs from current JS or from its recording has one label:\n\n"
        "- **ours-wrong**: differs from current JS on the same data. No further proof is required.\n"
        "- **unproven**: differs from the recording and JS gave nothing comparable. Counted with ours-wrong.\n"
        "- **recording-differs-from-current-server**: equal to current JS; both differ from the recording. "
        "Not a bug in this server. The ledger row carries the recording date.\n"
        "- **data-differs**: the JS run used different data than this server for that call. "
        "None are claimed in this run.\n\n"
        "The kind is the first that applies, in the order of the rows below, measured against JS for "
        "ours-wrong and against the recording otherwise.\n")
    for r in RELEASES:
        counts = defaultdict(Counter)
        for x in ledgers[r]:
            if x["label"] in LABELS:
                counts[x["kind"]][x["label"]] += 1
        rows = [(k, *(counts[k][c] for c in LABELS), sum(counts[k].values())) for k in KINDS]
        rows.append(("**Total**", *(sum(counts[k][c] for k in KINDS) for c in LABELS),
                     sum(sum(v.values()) for v in counts.values())))
        lines.append(f"{r.upper()}:\n\n" + table(("Kind", *LABELS, "Total"), rows) + "\n")
        wrong = [x for x in ledgers[r] if x["label"] in ("ours-wrong", "unproven")]
        also = sum(1 for x in wrong if x["vs_recording"] == "match")
        lines.append(f"Of the {len(wrong)} {r.upper()} calls counted against this server, {also} match their "
                     f"recording (this server gives the recorded answer and current JS gives another).\n")
        groups = Counter((x["operation"], x["kind"], (x.get("kind_detail") or "")[:70]) for x in wrong)
        lines.append(f"Largest {r.upper()} ours-wrong groups (operation, kind, differing fields):\n\n" + table(
            ("Calls", "Operation", "Kind", "Detail"),
            [(n, f"`{op}`", kind, f"`{detail}`" if detail else "") for (op, kind, detail), n in groups.most_common(8)])
            + "\n")
    lines.append(f"Ledgers, one row per recorded call: `{out.relative_to(ROOT)}/replay-labels-r4.jsonl.gz`, "
                 f"`{out.relative_to(ROOT)}/replay-labels-r5.jsonl.gz` (written by `tools/label_differences.py`).\n")

    lines.append("### The JS server used as oracle\n")
    lines.append(
        f"- Checkout `{js['js_checkout']}`, commit `{js['js_commit']}` (\"{js['js_commit_subject']}\"), "
        f"tracked files clean: {str(js['js_worktree_clean']).lower()}, Node {js['node']}. This is the "
        "FHIRsmith branch that carries the `sqlite-v2` providers; FHIRsmith `main` cannot open the edition "
        "files this server uses, so `main` itself was not run.\n"
        f"- Configuration is generated from this server's resolved manifest by `tools/js_oracle.py`; the "
        f"generated `library.yml`, `config.json` and `setup.json` are in `{run}/js-r4` and `js-r5`. "
        f"`setup.json` is copied to `{out.relative_to(ROOT)}/js-setup-r4.json` and `js-setup-r5.json`.\n"
        + editions_line(js) +
        "- The JS process runs offline (loopback only) with `$closure` disabled.\n"
        "- Known configuration differences:")
    lines += [f"  - {d}" for d in js["known_configuration_differences"]]
    lines.append("")
    return "\n".join(lines)


def editions_line(js):
    """Which edition files JS reads: the Rust manifest's own, or the FHIRsmith database a
    sqlite-v2 edition was converted from (tools/js_oracle.py `converted_from`)."""
    eds = js["editions"]
    same = [e for e in eds if e.get("js_file", e["edition_file"]) == e["edition_file"]]
    other = [e for e in eds if e not in same]
    defaults = ", ".join(f"`{e['js_source']}`" for e in eds if e["unversioned_default_in_js"])
    text = (f"- Editions: {len(same)} of the {len(eds)} edition files of the Rust manifest are attached to JS "
            "by the same path. ")
    if other:
        text += ("The other " + str(len(other)) + " are sqlite-v2 conversions that the JS branch reads only "
                 "with its own provider, so JS loads the FHIRsmith database each was converted from (named "
                 "and checked by sha256 in the edition's provenance): " + "; ".join(
                     f"`{Path(e['edition_file']).name}` from `{Path(e['js_file']).name}`" for e in other)
                 + ". ")
    return text + f"Unversioned defaults in JS: {defaults}.\n"


def official(run, release):
    summary = json.loads((run / f"official-{release}/scoped-summary.json").read_text())
    invocation = json.loads((run / f"official-{release}/invocation.json").read_text())
    results = json.loads((run / f"official-{release}/test-results.json").read_text())
    manifest = json.loads((TESTS / "tests/test-cases.json").read_text())
    alternative = {(s["name"], t["name"]) for s in manifest["suites"] for t in s["tests"]
                   if any(k.startswith("response:") for k in t)}
    rows = {}
    for suite in manifest["suites"]:
        name = suite["name"]
        got = summary.get(name) or {}
        statuses = got.get("statuses", {})
        ran = next((s["tests"] for s in results["suites"] if s["name"] == name), [])
        errors = [t["name"] for t in ran if "status" not in t]
        untested = sum(1 for t in errors if (name, t) in alternative)
        skips = Counter(s["reason"] for s in got.get("skips", []))
        rows[name] = {
            "published": len(suite["tests"]), "passed": statuses.get("pass", 0), "failed": statuses.get("fail", 0),
            "runner_error_untested": untested, "runner_error_other": statuses.get("error", 0) - untested,
            "skipped": sum(skips.values()), "skip_reasons": dict(skips),
            "not_run": got.get("not_run") or (None if name in summary else "suite not selected"),
        }
    return {"invocation": invocation, "suites": rows}


def official_section(run, out):
    data = {r: official(run, r) for r in RELEASES}
    (out / "official-suites.json").write_text(json.dumps(data, indent=1, sort_keys=True) + "\n")
    package = json.loads((TESTS / "package.json").read_text())
    lines = [
        f"Test package `hl7.fhir.uv.tx-ecosystem#current`, version {package.get('original-version')}, built "
        f"{package['date'][:8]}. Runner: the stock Java validator `txTests` "
        "(`tools/ecosystem_official.py`), no fixture tolerances, no excluded suites or operations. "
        "The denominator is every published case.\n"]
    rows = []
    for r in RELEASES:
        s = data[r]["suites"].values()
        total = sum(x["published"] for x in s)
        rows.append((r.upper(), len(data[r]["suites"]), total, f"**{sum(x['passed'] for x in s)}**",
                     sum(x["failed"] for x in s), sum(x["runner_error_other"] for x in s),
                     sum(x["runner_error_untested"] for x in s), sum(x["skipped"] for x in s),
                     sum(x["published"] for x in s if x["not_run"])))
    header = ("Published", "Passed", "Failed", "Runner error: server refused", "Untested: runner crash",
              "Skipped by runner", "Not run")
    lines.append(table(("Release", "Suites", *header), rows))
    lines.append(
        "\nColumns:\n\n"
        "- **Failed**: the runner compared the answer with the fixture and they differ, or the HTTP status is wrong.\n"
        "- **Runner error: server refused**: the runner raised an exception because the server answered with an "
        "error (for the `compare` and `related2` suites: \"Unknown terminology operation\"). Not passed.\n"
        "- **Untested: runner crash**: cases whose fixture offers alternative answers (`response:200` and "
        "`response:4xx`). The validator throws a NullPointerException on them before comparing, so the server's "
        "answer is not checked either way.\n"
        "- **Skipped by runner**: the validator itself excludes the case for the FHIR version or test mode in "
        "use; the reasons are in `official-suites.json`.\n")
    for r in RELEASES:
        inv = data[r]["invocation"]
        lines.append(f"{r.upper()} modes: {inv.get('runner_mode_line')}. {inv.get('server_version_line')}.\n")
    rows = []
    for name in data["r4"]["suites"]:
        a, b = data["r4"]["suites"][name], data["r5"]["suites"][name]

        def cells(x):
            if x["not_run"]:
                return [f"not run: {x['not_run']}", "", "", "", ""]
            return [x["passed"], x["failed"], x["runner_error_other"], x["runner_error_untested"], x["skipped"]]
        rows.append((f"`{name}`", a["published"], *cells(a), *cells(b)))
    short = ("pass", "fail", "refused", "untested", "skipped")
    lines.append(table(("Suite", "Published", *(f"R4 {c}" for c in short), *(f"R5 {c}" for c in short)), rows))
    lines.append("")
    return "\n".join(lines)


def tests_section(run, out):
    def parse(path):
        text = path.read_text()
        totals = Counter()
        for m in re.finditer(r"test result: \S+ (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; "
                             r"(\d+) filtered out", text):
            for key, value in zip(("passed", "failed", "ignored", "measured", "filtered"), m.groups()):
                totals[key] += int(value)
        reasons = Counter(m.group(1) or "no reason given"
                          for m in re.finditer(r"^test \S.* \.\.\. ignored(?:, (.*))?$", text, re.M))
        failed = sorted(set(re.findall(r"^test (\S+).* \.\.\. FAILED$", text, re.M)))
        exit_code = (re.findall(r"^exit (\d+)$", text, re.M) or ["missing"])[-1]
        return {"totals": dict(totals), "ignore_reasons": dict(reasons), "failed_tests": failed, "exit": exit_code}

    if not (run / "tests.log").exists():
        return "Not run for this run directory.\n"
    plain = parse(run / "tests.log")
    data = {"default": plain}
    lines = ["Command: `cargo test --release --locked --all-targets` on the same source tree.\n"]
    t = plain["totals"]
    rows = [("default", t.get("passed", 0), t.get("failed", 0), t.get("ignored", 0), plain["exit"])]
    if (run / "tests-ignored.log").exists():
        ignored = parse(run / "tests-ignored.log")
        data["ignored_only"] = ignored
        t = ignored["totals"]
        rows.append(("`-- --ignored` (only the ignored tests, local data present)", t.get("passed", 0),
                     t.get("failed", 0), t.get("ignored", 0), ignored["exit"]))
    lines.append(table(("Run", "Passed", "Failed", "Ignored", "cargo exit code"), rows))
    if plain["ignore_reasons"]:
        lines.append("\nReasons given for the tests ignored in the default run:\n")
        lines.append(table(("Tests", "Reason"), [(n, reason) for reason, n in
                                                 sorted(plain["ignore_reasons"].items(), key=lambda kv: -kv[1])]))
    for name, part in data.items():
        if part["failed_tests"]:
            lines.append(f"\nFailed in the {name.replace('_', ' ')} run: " +
                         ", ".join(f"`{t}`" for t in part["failed_tests"]) + ".")
    (out / "rust-tests.json").write_text(json.dumps(data, indent=1, sort_keys=True) + "\n")
    lines.append("")
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("run", type=Path)
    ap.add_argument("--status", type=Path, default=ROOT / "STATUS.md")
    ap.add_argument("--data", type=Path, default=ROOT / "benchmarks/status")
    args = ap.parse_args()
    run, out = args.run.resolve(), args.data.resolve()
    out.mkdir(parents=True, exist_ok=True)
    build = json.loads((run / "build.json").read_text())
    shutil.copy(run / "build.json", out / "build.json")
    for r in RELEASES:
        with (run / f"publisher-{r}/labels.jsonl").open("rb") as src, \
                gzip.GzipFile(out / f"replay-labels-{r}.jsonl.gz", "wb", mtime=0) as dst:
            shutil.copyfileobj(src, dst)
        shutil.copy(run / f"js-{r}/setup.json", out / f"js-setup-{r}.json")
    if (run / "probes/probes.txt").exists():
        shutil.copy(run / "probes/probes.txt", out / "feature-probes.txt")
    text = f"""# Status

Generated by `tools/status_report.py` from one run. Do not edit by hand; rerun
`tools/run_status.sh <run-dir> <server-binary>` and then `tools/status_report.py <run-dir>`.

- Run directory: `{run}`
- Server binary: sha256 `{build['binary_sha256']}`, release build of commit `{build['commit']}`
  (`src/` tree `{build['src_tree']}`, equal to that commit's `src/`: {str(build['src_matches_commit']).lower()})
- Manifest: `{build['manifest']}` (resolved copy in the run directory as `manifest.json`)
- Every number below is from that binary and that run directory. Data files: `{out.relative_to(ROOT)}/`.
- What the server does not implement is listed in [docs/not-implemented.md](docs/not-implemented.md).

## Publisher replay

{replay_section(run, out)}
## Official tx-ecosystem suite

{official_section(run, out)}
## Rust tests

{tests_section(run, out)}
## Checks that are not counted here

`tools/architecture_fixtures.py` keeps a hash of each previously labelled replay answer pair and reports how
many are "unchanged since labelled". That check shows only that an answer has not changed since someone
labelled it. It says nothing about whether the label was right, and it is not part of any count on this page.
"""
    args.status.write_text(text)
    print(f"wrote {args.status} and {out}")


if __name__ == "__main__":
    main()
