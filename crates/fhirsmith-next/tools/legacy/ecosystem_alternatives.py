#!/usr/bin/env python3
"""Diagnose published alternative outcomes without modifying official run artifacts."""

from argparse import ArgumentParser
from collections import Counter, defaultdict
import json
from pathlib import Path
import subprocess
import sys
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

from ecosystem_official import variants


def read(path):
    return json.loads(path.read_text())


def write(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n")


def observations(report):
    observed = defaultdict(list)
    for entry in read(report).get("test", []):
        actions = entry.get("action") or [{}]
        observed[entry["name"]].append(actions[0].get("operation", {}))
    return observed


def branch_case(case, branch, modes):
    expected = variants(case, f"response:{branch}", modes)
    if len(expected) != 1 or not isinstance(expected[0][1], str):
        return None
    # With no http-code field TxTester expects its usual successful response.
    single = {
        k: v
        for k, v in case.items()
        if k != "http-code" and k != "response" and not k.startswith("response:")
    }
    single["response"] = expected[0][1]
    if branch != "200":
        single["http-code"] = branch
    return single


def raw_fields(resource):
    """Retain semantic fields without interpreting external/template messages."""
    expansion = resource.get("expansion") or {}
    links = [
        x.get("valueReference", {}).get("reference")
        for x in expansion.get("extension", [])
        if x.get("url") == "http://hl7.org/fhir/StructureDefinition/expansion-issue"
    ]
    outcomes = {
        f"#{x.get('id')}": x
        for x in resource.get("contained", [])
        if x.get("resourceType") == "OperationOutcome"
    }

    def issue_fields(issue):
        return {
            "severity": issue.get("severity"),
            "code": issue.get("code"),
            "typed_codes": [
                [coding.get("system"), coding.get("code")]
                for coding in issue.get("details", {}).get("coding", [])
            ],
            "message_ids": [
                x.get("valueString")
                for x in issue.get("extension", [])
                if x.get("url")
                == "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id"
            ],
        }

    issues = (
        resource.get("issue")
        if resource.get("resourceType") == "OperationOutcome"
        else [
            issue for link in links for issue in outcomes.get(link, {}).get("issue", [])
        ]
    )
    return {
        "resource_type": resource.get("resourceType"),
        "total": expansion.get("total"),
        "contains": [
            [row.get("system"), row.get("code"), row.get("display")]
            for row in expansion.get("contains", [])
        ],
        "linked_outcomes": len([v for v in links if v in outcomes]),
        "unresolved_references": [v for v in links if v not in outcomes],
        "issues": [issue_fields(x) for x in issues or []],
    }


def raw_evidence(out, name, expected_resource):
    suite, test = name.split("/", 1)
    wanted = raw_fields(expected_resource)
    candidates = []
    for branch in ("200", "4xx"):
        for suffix in ("response", "error"):
            path = (
                out
                / f"expect-{branch}"
                / "conversions/r4"
                / suite
                / f"{test}.{suffix}.json"
            )
            if not path.exists():
                continue
            actual = raw_fields(read(path))
            if actual["resource_type"] != wanted["resource_type"]:
                continue
            candidates.append(
                {
                    "path": str(path.relative_to(out)),
                    "fields": actual,
                    "field_matches": {k: v == actual[k] for k, v in wanted.items()},
                    "contains_membership_matches": Counter(
                        map(tuple, wanted["contains"])
                    )
                    == Counter(map(tuple, actual["contains"])),
                }
            )
    return {"fixture_fields": wanted, "converted_r4_candidates": candidates}


def original_artifacts(official, name):
    suite, separator, test = name.partition("/")
    if not separator:
        return []
    directory = official / "conversions/r4" / suite
    return sorted(
        str(path.relative_to(official)) for path in directory.glob(f"{test}.*")
    )


def selected_field_failures(evidence):
    if not evidence["branch"]:
        return ["unpublished HTTP outcome"]
    failures = [key for key, equal in evidence["field_matches"].items()
                if key != "contains" and not equal]
    if not evidence["contains_membership_matches"]:
        failures.append("contains membership, display or multiplicity")
    if not evidence["complete_rows_match"]:
        failures.append("complete expansion rows (including typed properties)")
    native = evidence["native_expansion_fields"]
    if native["expected"] != native["actual"]:
        failures.append("expansion property declarations")
    if evidence["response_fields"]["unresolved_references"]:
        failures.append("unresolved expansion-issue reference")
    return failures


def standalone_selection(manifest, suite_names, modes):
    """Select from published suites directly, with no Java report or Java process."""
    cases = {}
    for suite_name in suite_names:
        suite = next((s for s in manifest["suites"] if s["name"] == suite_name), None)
        if not suite:
            raise ValueError(f"Unknown suite {suite_name}")
        if suite.get("mode") and suite["mode"] not in modes:
            raise ValueError(f"Selected suite {suite_name} requires mode {suite['mode']}")
        for case in suite["tests"]:
            if case.get("disabled") or case.get("http-code") != "200|4xx":
                continue
            if case.get("mode") and case["mode"] not in modes:
                continue
            if case.get("version") and case["version"] not in ("5.0", "5.0.0"):
                raise ValueError(f"Verify release selection for {case['name']}")
            key = f"{suite_name}/{case['name']}"
            branches = {branch: branch_case(case, branch, modes) for branch in ("200", "4xx")}
            if key in cases or not all(branches.values()):
                raise ValueError(f"Ambiguous test name or fixture branch: {key}")
            cases[key] = branches
    if not cases:
        raise ValueError("No alternative-response tests in the selected suites")
    return cases


def direct_r5(args, manifest, modes, tests, cases, original_errors, unexplained):
    """Post published R5 fixtures and their suite setup as isolated requests."""
    endpoint = args.url.rstrip("/") + "/ValueSet/$expand"
    suites = {suite["name"]: suite for suite in manifest["suites"]}
    report = {}
    for name, alternatives in cases.items():
        suite, _, test = name.partition("/")
        fixture = alternatives["200"]
        requests = variants(fixture, "request", modes)
        if fixture["operation"] != "expand" or len(requests) != 1 or not requests[0][1]:
            raise ValueError(f"Unsupported direct request: {name}")
        payload = read(tests / requests[0][1])
        for path in suites[suite].get("setup", []):
            payload["parameter"].append(
                {"name": "tx-resource", "resource": read(tests / path)}
            )
        request = Request(
            endpoint,
            json.dumps(payload).encode(),
            {
                "Content-Type": "application/fhir+json; fhirVersion=5.0",
                "Accept": "application/fhir+json; fhirVersion=5.0",
            },
        )
        try:
            response = urlopen(request, timeout=60)
        except HTTPError as error:
            response = error
        with response:
            status = response.status
            result = json.load(response)
        branch = "200" if status == 200 else "4xx" if 400 <= status < 500 else None
        filename = f"{suite}-{test}"
        write(args.out / f"{filename}.request.json", payload)
        write(args.out / f"{filename}.response.json", result)

        evidence = {
            "official": original_errors.get(name),
            "status": status,
            "branch": branch,
        }
        if branch:
            selected = alternatives[branch]["response"]
            expected = read(tests / selected)
            wanted, actual = raw_fields(expected), raw_fields(result)
            # These alternative fixtures have literal contains rows. Ignore only
            # top-level sibling order, retaining duplicates and nested values.
            def complete_rows(body):
                return Counter(json.dumps(row, sort_keys=True)
                               for row in body.get("expansion", {}).get("contains", []))

            evidence.update(
                complete_rows_match=complete_rows(expected) == complete_rows(result),
                fixture=selected,
                fixture_fields=wanted,
                response_fields=actual,
                field_matches={
                    key: value == actual[key] for key, value in wanted.items()
                },
                contains_membership_matches=Counter(map(tuple, wanted["contains"]))
                == Counter(map(tuple, actual["contains"])),
                native_expansion_fields={
                    "expected": expected.get("expansion", {}).get("property", []),
                    "actual": result.get("expansion", {}).get("property", []),
                },
            )
        evidence["failed_checks"] = selected_field_failures(evidence)
        report[name] = evidence
    write(
        args.out / "direct-r5.json",
        {
            "official_run": str(args.official.resolve()) if args.official else None,
            "modes": sorted(modes),
            "direct_r5": report,
            "other_runner_errors": unexplained,
        },
    )
    print(f"Direct R5 outcomes: {dict(Counter(r['branch'] for r in report.values()))}")
    for name, result in report.items():
        if result["failed_checks"]:
            print(f"{name}: {', '.join(result['failed_checks'])}")
    if unexplained or not report:
        return 2
    return int(any(result["failed_checks"] for result in report.values()))


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument(
        "--official", type=Path, help="Unmodified official run directory"
    )
    parser.add_argument("--validator", type=Path)
    parser.add_argument("--suites", nargs="+", help="Standalone alternative-response suites (direct R5 only)")
    parser.add_argument("--modes", nargs="+", help="Standalone fixture modes (direct R5 only)")
    parser.add_argument(
        "--direct-r5",
        action="store_true",
        help="Compare native R5 HTTP responses with published alternative outcomes",
    )
    parser.add_argument("--url", required=True)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument(
        "--tests",
        type=Path,
        default=Path.home()
        / ".fhir/packages/hl7.fhir.uv.tx-ecosystem#current/package/tests",
    )
    parser.add_argument("--externals", type=Path)
    args = parser.parse_args()
    if not args.direct_r5 and not args.validator:
        parser.error("--validator is required for Java diagnostics")
    if args.direct_r5:
        parsed = urlsplit(args.url)
        local = parsed.scheme == "http" and parsed.hostname in {
            "127.0.0.1",
            "::1",
            "localhost",
        }
        if not parsed.path.rstrip("/").endswith("/r5") or not (
            local or parsed.scheme == "https"
        ):
            parser.error("--direct-r5 requires an HTTPS or loopback HTTP /r5 endpoint")
    if not args.official and not args.direct_r5:
        parser.error("Java diagnostics require --official")
    if args.official and (args.suites or args.modes):
        parser.error("--official supplies the recorded suites and modes")
    args.out.mkdir(parents=True, exist_ok=False)
    tests = args.tests.resolve()
    manifest = read(tests / "test-cases.json")
    if not args.official:
        modes = set(args.modes or ["general", "tx.fhir.org", "loinc", "snomed"])
        suites = args.suites or ["simple-cases", "overload", "loinc", "snomed"]
        cases = standalone_selection(manifest, suites, modes)
        return direct_r5(args, manifest, modes, tests, cases, {}, [])
    modes = set(read(args.official / "invocation.json")["reported_modes"])
    results = [
        (name, occurrence, action)
        for name, actions in observations(args.official / "report.json").items()
        for occurrence, action in enumerate(actions, 1)
        if action.get("result") == "error"
    ]
    cases_by_name = defaultdict(list)
    for suite in manifest["suites"]:
        for case in suite["tests"]:
            cases_by_name[f"{suite['name']}/{case['name']}"].append(case)

    cases, original_errors, unexplained = {}, {}, []
    for name, occurrence, observation in results:
        found = cases_by_name.get(name, [])
        if (
            occurrence == 1
            and len(found) == 1
            and found[0].get("http-code") == "200|4xx"
        ):
            branches = {
                branch: branch_case(found[0], branch, modes)
                for branch in ("200", "4xx")
            }
            if all(branches.values()):
                cases[name] = branches
                original_errors[name] = observation
                continue
        unexplained.append(
            {
                "name": name,
                "occurrence": occurrence,
                "official": observation,
                "manifest_candidates": found,
                "official_r4_artifacts": original_artifacts(args.official, name),
            }
        )

    if args.direct_r5:
        return direct_r5(
            args, manifest, modes, tests, cases, original_errors, unexplained
        )

    branch_results = {}
    for branch in ("200", "4xx"):
        if not cases:
            break
        scoped = []
        for suite in manifest["suites"]:
            selected = [
                cases[key][branch]
                for case in suite["tests"]
                if (key := f"{suite['name']}/{case['name']}") in cases
            ]
            if selected:
                scoped.append({**suite, "tests": selected})
        fixtures = args.out / f"fixtures-{branch}"
        fixtures.mkdir()
        for source in tests.iterdir():
            if source.name != "test-cases.json":
                (fixtures / source.name).symlink_to(
                    source, target_is_directory=source.is_dir()
                )
        write(fixtures / "test-cases.json", {**manifest, "suites": scoped})
        outcome = args.out / f"expect-{branch}"
        command = [
            sys.executable,
            str(Path(__file__).with_name("ecosystem_official.py")),
            "--validator",
            str(args.validator),
            "--url",
            args.url,
            "--tests",
            str(fixtures),
            "--externals",
            str(args.externals or tests / "messages-tx.fhir.org.json"),
            "--out",
            str(outcome),
            "--general-only",
            "--suites",
            *[suite["name"] for suite in scoped],
        ]
        for mode in sorted(modes - {"general"}):
            command.extend(["--mode", mode])
        with (args.out / f"expect-{branch}.log").open("w") as log:
            run = subprocess.run(
                command, stdout=log, stderr=subprocess.STDOUT, check=False
            )
        report = outcome / "report.json"
        branch_results[branch] = {
            "wrapper_exit_code": run.returncode,
            "cases": observations(report) if report.exists() else {},
        }

    diagnostics = {}
    for name, case in cases.items():
        diagnostics[name] = {
            "official": original_errors.get(name),
            "official_r4_artifacts": original_artifacts(args.official, name),
            "alternatives": {
                branch: {
                    "published_fixture": c["response"],
                    "java_comparison": next(
                        iter(branch_results[branch]["cases"].get(name, [])), None
                    ),
                    "r4_evidence": raw_evidence(
                        args.out, name, read(tests / c["response"])
                    ),
                }
                for branch, c in case.items()
            },
        }
    write(
        args.out / "diagnostics.json",
        {
            "official_run": str(args.official.resolve()),
            "official_error_count": len(results),
            "modes": sorted(modes),
            "published_alternatives": diagnostics,
            "other_runner_errors": unexplained,
            "branch_exit_codes": {
                k: v["wrapper_exit_code"] for k, v in branch_results.items()
            },
        },
    )
    for branch, result in branch_results.items():
        counts = Counter(c.get("result") for cs in result["cases"].values() for c in cs)
        print(f"Expected {branch}: {dict(counts)}")
    print(
        f"Official errors: {len(cases)} with published alternatives, {len(unexplained)} other"
    )
    return 2 if any(v["wrapper_exit_code"] == 2 for v in branch_results.values()) else 0


if __name__ == "__main__":
    raise SystemExit(main())
