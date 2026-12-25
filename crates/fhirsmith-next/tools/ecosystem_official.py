#!/usr/bin/env python3
"""Run the official Java TxTester against the standalone terminology server."""
import argparse
import collections
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit


# The default run is the full published manifest: every suite and every
# operation. Anything left out must be named on the command line and is
# printed and recorded in invocation.json and scoped-summary.json.


def variants(test, attribute, modes):
    active = [name for name in (f"{attribute}:{mode}" for mode in sorted(modes))
              if isinstance(test.get(name), str)]
    return [(name, test[name]) for name in active] or [(attribute, test.get(attribute))]


def page_identity(rows):
    if not isinstance(rows, list) or any(
        not isinstance(row, dict) or row.get("contains")
        or not isinstance(row.get("system"), str) or "$" in row["system"]
        or not isinstance(row.get("code"), str) or "$" in row["code"]
        for row in rows
    ):
        return None
    return [(row["system"], row["code"]) for row in rows]


def cpt_policy_responses(tests, catalog):
    """Apply the two reviewed fixture deltas using the independent CPT 2023 source."""
    hashes = {
        "100": ("cfec4dda1084eb7c58f28f458fef1afc55da4afb291a5b439fc3e27e257ee66d",
                "a654c925196c882f8847a340df936ce5cbb1abcc8fd9d2167cca090ef25c56b7"),
        "1000": ("d53a6e6bf1edf8a55f001c71e6ccb9723d261e5f79a8fb1ae7b9fd77908b096d",
                 "a02400be8782815bb09e86ca5a91fd7a1a10a2a6b286efa18c16a24a729f7dc7"),
    }
    overrides = {}
    with sqlite3.connect(catalog.resolve().as_uri() + "?mode=ro", uri=True) as db:
        # FHIRsmith's CPT database, or its tx-terminology/1 conversion (tx-import convert cpt)
        legacy = db.execute("SELECT count(*) FROM sqlite_master WHERE name='Concepts'").fetchone() == (1,)
        if legacy:
            version, = db.execute("SELECT value FROM Information WHERE name='version'").fetchone()
            size = db.execute("SELECT count(*) FROM Concepts").fetchone()
        else:
            version, = db.execute("SELECT version FROM code_system WHERE served=1").fetchone()
            size = db.execute("SELECT count(*) FROM concept").fetchone()
        if version != "2023" or size != (11064,):
            raise ValueError("These CPT fixture tolerances require the reviewed 2023 catalog")
        for case, digests in hashes.items():
            request, response = [tests / f"bugs/expand-cpt-{case}-{kind}.json"
                                 for kind in ("request", "response")]
            if tuple(hashlib.sha256(p.read_bytes()).hexdigest() for p in (request, response)) != digests:
                raise ValueError(f"CPT {case} fixture changed and needs adjudication")
            expected = json.loads(response.read_text())
            expansion = expected["expansion"]
            if case == "1000":
                del expected["contained"]
                del expansion["$count-arrays$"]
                expansion["extension"] = [e for e in expansion["extension"]
                                          if not e["url"].endswith("/expansion-issue")]
            count = next(p["valueInteger"] for p in expansion["parameter"] if p["name"] == "count")
            rows = db.execute("""
                SELECT c.code, (SELECT d.value FROM Designations d WHERE d.code=c.code
                                AND d.type='display' ORDER BY d.sequence LIMIT 1)
                FROM Concepts c ORDER BY c.rowid LIMIT ?
            """ if legacy else """
                SELECT c.code, (SELECT i.text FROM item i JOIN literal t ON t.subject_id=i.id
                                JOIN property p ON p.id=t.property_id AND p.code='designationType'
                                WHERE i.concept_id=c.id AND i.kind=0 AND t.value='display'
                                ORDER BY i.id LIMIT 1)
                FROM concept c ORDER BY c.id LIMIT ?
            """, (count,))
            # Java sorts the actual flat page by code before comparing it.
            expansion["contains"] = [{"system": "http://www.ama-assn.org/go/cpt",
                                      "code": code, "display": display} for code, display in sorted(rows)]
            overrides[str(response.relative_to(tests))] = expected
    return overrides


def paging_case(test, suite, outcome, skip, modes, tests, output, release, overrides=None):
    if test["operation"] != "expand":
        return None
    requests = variants(test, "request", modes)
    if len(requests) != 1 or not isinstance(requests[0][1], str):
        return None
    request = json.loads((tests / requests[0][1]).read_text())
    arguments = {}
    for p in request.get("parameter", []):
        if p.get("name") in {"offset", "count"}:
            arguments[p["name"]] = p.get("valueInteger", p.get("valueString"))
    if not arguments:
        return None

    record = {
        "suite": suite, "test": test["name"], "parameters": arguments,
        "official_result": outcome.get("result", "skip"), "skip_reason": skip,
    }
    expected = variants(test, "response", modes)
    record["expected_variants"] = dict(expected)
    if skip or len(expected) != 1 or not isinstance(expected[0][1], str):
        return record
    path = expected[0][1]
    response_fixture = (overrides or {}).get(path) or json.loads((tests / path).read_text())
    fixture = response_fixture.get("expansion", {})
    expected_rows = fixture.get("contains")
    count_only = "contains" in fixture.get("$count-arrays$", [])
    record["contains_comparison"] = (
        "count-only" if count_only else "literal membership" if page_identity(expected_rows) is not None
        else "fixture pattern or no expansion"
    )
    raw_path = output / "conversions" / release / suite / f"{test['name']}.response.json"
    if raw_path.exists():
        response = json.loads(raw_path.read_text())
        record[f"raw_{release}_response"] = str(raw_path.relative_to(output))
        if response.get("resourceType") != "ValueSet" or not isinstance(response.get("expansion"), dict):
            return record
        got = response["expansion"].get("contains", [])
        record["actual_count"] = len(got)
        if isinstance(expected_rows, list):
            record["expected_count"] = len(expected_rows)
        if not count_only and (wanted := page_identity(expected_rows)) is not None:
            actual = page_identity(got)
            if actual is not None:
                record["fixture_system_code_membership_matches"] = collections.Counter(wanted) == collections.Counter(actual)
                record["fixture_system_code_order_matches"] = wanted == actual
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--validator", required=True, type=Path)
    parser.add_argument("--tests", type=Path,
                        default=Path.home() / ".fhir/packages/hl7.fhir.uv.tx-ecosystem#current/package/tests")
    parser.add_argument("--externals", type=Path,
                        help="Official message overrides, defaults to the bundled tx.fhir.org file")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--url", default="http://127.0.0.1:19730/r4")
    parser.add_argument("--suites", nargs="+",
                        help="Run only these suites. Default: every suite in the published manifest. "
                             "Unselected suites are printed and recorded as not run")
    parser.add_argument("--exclude-suite", action="append", default=[], metavar="SUITE",
                        help="Leave a published suite out of the run; printed and recorded")
    parser.add_argument("--exclude-operation", action="append", default=[], metavar="OPERATION",
                        help="Leave cases with this manifest operation out of the run; printed and recorded")
    parser.add_argument("--general-only", action="store_true",
                        help="Do not activate provider and named reference modes from selected suites")
    parser.add_argument("--mode", action="append", default=[],
                        help="Activate an additional published reference mode")
    parser.add_argument("--published-4xx-only", action="store_true",
                        help="Diagnostic run of multi-outcome fixtures using the published 4xx branch")
    parser.add_argument("--native-cpt-catalog", type=Path,
                        help="Apply reviewed native order and uncapped CPT paging expectations using this 2023 SQLite catalog")
    parser.add_argument("--tight", action="store_true",
                        help="Compare as the validator's server mode does (TxTester tight = true): the "
                             "server's extensions are not scrubbed before comparison. See tools/txtests_tight")
    args = parser.parse_args()
    parsed = urlsplit(args.url)
    release = parsed.path.rstrip("/").rsplit("/", 1)[-1]
    if release not in {"r4", "r5"}:
        parser.error("Endpoint URL must end in /r4 or /r5")
    local_http = parsed.scheme == "http" and parsed.hostname in {"127.0.0.1", "::1", "localhost"}
    if not local_http and parsed.scheme != "https":
        parser.error("Use HTTPS or a loopback HTTP endpoint")
    args.out.mkdir(parents=True, exist_ok=True)
    if (args.out / "report.json").exists():
        parser.error("Use a fresh output directory")
    tests = args.tests.resolve()
    externals = (args.externals or tests / "messages-tx.fhir.org.json").resolve()
    manifest = json.loads((tests / "test-cases.json").read_text())
    published = [suite["name"] for suite in manifest["suites"]]
    names = set(published)
    if missing := (set(args.suites or ()) | set(args.exclude_suite)) - names:
        parser.error("Unknown suites: " + ", ".join(sorted(missing)))
    published_cases = {suite["name"]: len(suite["tests"]) for suite in manifest["suites"]}
    not_run = {}
    for name in published:
        if name in args.exclude_suite:
            not_run[name] = "excluded with --exclude-suite"
        elif args.suites and name not in args.suites:
            not_run[name] = "not selected with --suites"
    args.suites = [name for name in published if name not in not_run]
    excluded_operations = frozenset(args.exclude_operation)
    print(f"Published manifest: {len(published)} suites, {sum(published_cases.values())} cases")
    if not_run or excluded_operations:
        for name, why in not_run.items():
            print(f"EXCLUDED suite {name} ({published_cases[name]} cases): {why}")
        for op in sorted(excluded_operations):
            count = sum(case["operation"] == op for suite in manifest["suites"]
                        if suite["name"] not in not_run for case in suite["tests"])
            print(f"EXCLUDED operation {op} ({count} cases in selected suites): --exclude-operation")
    else:
        print("No exclusions: all published suites and operations are handed to the runner")
    skipped = collections.defaultdict(list)
    selected = collections.defaultdict(list)
    scoped = []
    modes = {"general", *args.mode}
    for suite in manifest["suites"]:
        name = suite["name"]
        if name not in args.suites:
            continue
        if suite.get("mode") and not args.general_only:
            modes.add(suite["mode"])
        cases = []
        for case in suite["tests"]:
            if args.published_4xx_only:
                if "response:4xx" not in case or "response:200" not in case:
                    continue
                case = {k:v for k,v in case.items() if not k.startswith("response:")} | {
                    "response":case["response:4xx"], "http-code":"4xx"}
            op = case["operation"]
            reason = None
            if op in excluded_operations:
                reason = f"operation {op} excluded with --exclude-operation"
            if reason:
                skipped[name].append({"test": case["name"], "reason": reason})
            else:
                cases.append(case)
                selected[name].append(case)
        scoped.append({**suite, "tests": cases})

    overrides = cpt_policy_responses(tests, args.native_cpt_catalog) if args.native_cpt_catalog and "bugs" in args.suites else {}
    with TemporaryDirectory(dir=args.out.resolve(), prefix="fixtures-") as fixture_dir:
        fixtures = Path(fixture_dir)
        for source in tests.iterdir():
            if overrides and source.name == "bugs":
                (fixtures / "bugs").mkdir()
                for child in source.iterdir():
                    target = fixtures / child.relative_to(tests)
                    if str(child.relative_to(tests)) in overrides:
                        target.write_text(json.dumps(overrides[str(child.relative_to(tests))]))
                    else:
                        target.symlink_to(child)
            elif source.name != "test-cases.json":
                (fixtures / source.name).symlink_to(source, target_is_directory=source.is_dir())
        (fixtures / "test-cases.json").write_text(json.dumps({**manifest, "suites": scoped}))
        command = ["java", f"-Djava.io.tmpdir={fixtures}"]
        if local_http:
            # Validators 7.0.5 and later reject plain HTTP before reading local metadata.
            # Apply temporary, per-process settings to the trusted fixture run.
            settings = fixtures / "validator-settings.json"
            settings.write_text('{"ssrfProtectionEnabled":false}')
            command.append(f"-Dfhir.settings.path={settings}")
        if args.tight:
            classes = fixtures / "tight-classes"
            source = Path(__file__).resolve().parent / "txtests_tight" / "TxTestsTight.java"
            subprocess.run(["javac", "-cp", str(args.validator.resolve()), "-d", str(classes), str(source)], check=True)
            command += ["-cp", f"{args.validator.resolve()}:{classes}", "TxTestsTight", str(fixtures), args.url,
                        str(args.out.resolve()), str(externals), *sorted(modes - {"general"})]
        else:
            command += ["-jar", str(args.validator.resolve()), "txTests", "-tx", args.url,
                        "-test-version", str(fixtures), "-externals", str(externals),
                        "-output", str(args.out.resolve())]
            for mode in sorted(modes - {"general"}):
                command.extend(["-mode", mode])
        with (args.out / "runner.log").open("w") as log:
            completed = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=False)

    log_lines = (args.out / "runner.log").read_text().splitlines()
    mode_line = next((line for line in log_lines if line.startswith("Testing Modes:")), "")
    reported_modes = sorted(mode.strip() for mode in mode_line.partition(":")[2].split("|") if mode.strip())
    expected_version = {"r4": "4.0", "r5": "5.0"}[release]
    version_line = next((line for line in log_lines if line.startswith("Server version ")), "")
    (args.out / "invocation.json").write_text(json.dumps({
        "fhir_release": release,
        "fixture_tolerances": ({"bugs/cpt-100": ["native-cpt-order"],
                                "bugs/cpt-1000": ["uncapped-cpt-page", "native-cpt-order"]}
                               if overrides else {}), "server_version_line": version_line,
        "published_4xx_only": args.published_4xx_only, "tight": args.tight,
        "mode_policy": "general-only" if args.general_only else "suite-modes",
        "published_suites": len(published), "published_cases": sum(published_cases.values()),
        "suites_not_run": {name: {"cases": published_cases[name], "reason": why}
                           for name, why in not_run.items()},
        "excluded_operations": sorted(excluded_operations),
        "suite_names": args.suites, "requested_modes": sorted(modes), "reported_modes": reported_modes,
        "runner_mode_line": mode_line, "official_exit_code": completed.returncode,
    }, indent=2) + "\n")
    if not version_line.startswith(f"Server version {expected_version} "):
        print(f"Expected FHIR {expected_version}, runner reported {version_line!r}")
        return 2
    if reported_modes != sorted(modes):
        print(f"Requested modes {sorted(modes)} differ from Java runner modes {reported_modes}.")
        return 2

    results = args.out / "test-results.json"
    if not results.exists():
        print(f"Java runner did not produce test results. See {args.out / 'runner.log'}.")
        return 2
    # A suite may reuse a name for distinct cases. The Java report preserves
    # manifest order and records mode/version skips alongside executed cases.
    observed = collections.defaultdict(collections.deque)
    for entry in json.loads((args.out / "report.json").read_text()).get("test", []):
        actions = entry.get("action") or [{}]
        observed[entry["name"]].append(actions[0].get("operation", {}))
    suite_modes = {suite["name"]: suite.get("mode") for suite in scoped}
    report = {}
    paging = []
    for suite in args.suites:
        row = collections.Counter()
        for test in selected[suite]:
            name = test["name"]
            occurrences = observed[f"{suite}/{name}"]
            outcome = occurrences.popleft() if occurrences else {}
            reason = None
            if outcome.get("result") in {"pass", "fail", "error"}:
                row[outcome["result"]] += 1
            else:
                reason = "excluded by Java mode or FHIR version rule"
                if test.get("disabled"):
                    reason = "disabled by the official fixture"
                elif test.get("mode") and test["mode"] not in modes:
                    reason = f"requires mode {test['mode']}"
                elif suite_modes.get(suite) and suite_modes[suite] not in modes:
                    reason = f"requires suite mode {suite_modes[suite]}"
                elif test.get("version"):
                    reason = f"requires FHIR {test['version']}"
                skipped[suite].append({"test": name, "reason": reason})
            record = paging_case(test, suite, outcome, reason, set(reported_modes), tests, args.out, release, overrides)
            if record:
                paging.append(record)
        report[suite] = {"published": published_cases[suite], "statuses": row, "skips": skipped[suite]}
        print(f"{suite}: {row['pass']} passed, {row['fail']} failed, {row['error']} runner errors, "
              f"{len(skipped[suite])} skipped of {published_cases[suite]} published")
    for name, why in not_run.items():
        report[name] = {"published": published_cases[name], "statuses": {}, "skips": [], "not_run": why}
        print(f"{name}: NOT RUN ({published_cases[name]} published cases): {why}")
    totals = collections.Counter()
    for row in report.values():
        totals.update(row["statuses"])
    print(f"TOTAL: {totals['pass']} passed, {totals['fail']} failed, {totals['error']} runner errors "
          f"of {sum(published_cases.values())} published cases in {len(published)} suites; "
          f"{sum(published_cases[n] for n in not_run)} cases in {len(not_run)} suites not run")
    (args.out / "scoped-summary.json").write_text(json.dumps(report, indent=2) + "\n")
    (args.out / "paging-fixtures.json").write_text(json.dumps(paging, indent=2) + "\n")
    return completed.returncode


if __name__ == "__main__":
    raise SystemExit(main())
