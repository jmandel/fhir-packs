"""Collect drill-down data from registered local QA runs for the standalone dashboard."""
import hashlib
import json
import re
from collections import Counter, defaultdict
from pathlib import Path

# These exact test cases are the acceptance criteria recorded for TX-026.
OVERLAP_CASES = {
    "overload/" + name for name in (
        "expand-all", "expand-all-versioned", "expand-all-merged", "expand-exclude",
        "expand-exclude-merged", "expand-all-sysver", "expand-exclude-enum",
        "validate-bad-exclude-code1",
    )
}
# Link only narrow adjudicator findings. A link denotes related evidence;
# an historical mismatch can survive a verified tracker closeout.
REASONS = {
    "Historical cache rejection versus a replay-issued session": "TX-009",
    "Only nested coding versions differ, with possible parameter reordering": "TX-011",
    "Active ISO subdivision release and expansion parameters match pinned worker": "TX-022",
    "Expansion parameter projection omits draft warning and version and echoes includeDefinition": "TX-022",
    "Different first page of the same verified complete SNOMED selection": "TX-006",
    "UCUM designations match the pinned worker for all 1,000 rows": "TX-002",
    "Unknown SNOMED filter concept rejected with the pinned expansion issue": "TX-001",
    "Unsupported SNOMED operand rejected during preparation with the pinned validation issue": "TX-001",
    "Only the edition recorded in used-codesystem differs": "TX-013",
    "Earlier edition rejected a code recognized in a later edition": "TX-013",
    "Only the same-module SNOMED release identifier differs in batch entries": "TX-013",
}


# A diagnosis is valid only for the named case and its complete observed
# diagnostic. New failures remain unassigned until a control explains them.
OFFICIAL_SIGNATURES = json.loads(Path(__file__).with_name("official_case_evidence.json").read_text())
OFFICIAL_CAUSES = {
    "runner-alternative-response": "Java failed before dispatch when the fixture allowed multiple HTTP responses.",
    "snomed-default-release": "The same test passed when the default International edition was set to 20260701.",
    "runner-extension-removal": "Raw R4 contained the required CPT warning link; the Java comparison omitted it.",
    "source-order": "The CPT fixture order differs from the native provider on the local 2023 source at row 96.",
    "cdcrec-release": "The installed VSAC package binds CDCREC 1.2; the fixture expects 1.3.",
    "version-inventory": "The diagnostic lists the installed SNOMED releases, which differ from the fixture inventory.",
    "provider-unavailable": "The named fixture requests HGVS. This installation has no HGVS validator.",
}


def official(run, path):
    log_path = path.with_name("runner.log")
    log = log_path.read_text(errors="replace") if log_path.exists() else ""
    null_exceptions = set(re.findall(
        r"Tested ([^:\n]+):[^\n]*Exception: null\s+null\s+java\.lang\.NullPointerException", log
    ))
    cases = []
    counts = Counter()
    occurrences = Counter()
    for row in json.loads(path.read_text())["test"]:
        op = row["action"][0]["operation"]
        outcome = op["result"]
        name = row["name"]
        occurrences[name] += 1
        counts[outcome] += 1
        if outcome not in ("fail", "error"):
            continue
        item = {"name": name, "occurrence": occurrences[name], "result": outcome,
                "diagnostic": op.get("message", "")[:420]}
        signature = OFFICIAL_SIGNATURES.get(name)
        message = op.get("message", "")
        if outcome == "error" and not message and name.split("/")[-1] in null_exceptions:
            message = "java.lang.NullPointerException"
            item["diagnostic"] = message
        if signature and message and hashlib.sha256(message.encode()).hexdigest() in signature[1:]:
            cause = signature[0]
            item.update(cause=cause, explanation=OFFICIAL_CAUSES[cause])
            if cause in {"snomed-default-release", "cdcrec-release", "version-inventory"}:
                item["issue"] = "TX-013"
        if name in OVERLAP_CASES and outcome == "fail":
            item["issue"] = "TX-026"
        cases.append(item)
    if (counts["pass"], counts["fail"], counts["error"]) != (run["pass"], run["fail"], run["runner_error"]):
        raise ValueError(f"Official case counts differ from {run['id']}")
    return {"run": run["id"], "cases": cases, "cause_counts": dict(Counter(c.get("cause", "unassigned") for c in cases))}


def replay(run, path):
    groups = defaultdict(list)
    with path.open() as stream:
        for line in stream:
            row = json.loads(line)
            if row["outcome"] == "mismatch":
                groups[(row["class"], row["reason"], row["operation"])].append(row["id"])
    if sum(map(len, groups.values())) != run["mismatch"]:
        raise ValueError(f"Replay mismatch counts differ from {run['id']}")
    rows = []
    for (category, reason, operation), ids in sorted(groups.items(), key=lambda kv:-len(kv[1])):
        row = dict(category=category, reason=reason, operation=operation, ids=ids)
        if reason in REASONS:
            row["issue"] = REASONS[reason]
        rows.append(row)
    return {"run": run["id"], "groups": rows}


def published_r5_evidence(run, report_type):
    directory = Path(__file__).resolve().parents[1] / "benchmarks"
    filename = "r5-official-cases.json" if report_type == "official" else "r5-publisher-adjudication.json"
    doc = json.loads((directory / filename).read_text())
    registered = re.search(r"/runs/([\w./-]+)", run["evidence"])
    if not registered:
        return None
    run_path = Path(registered[1])
    if report_type == "official":
        if run_path != Path(doc["run"]) / "r5":
            return None
        cases = doc["cases"]
        counts = Counter(c["result"] for c in cases)
        if (counts["fail"], counts["error"]) != (run["fail"], run["runner_error"]):
            raise ValueError(f"Official case counts differ from {run['id']}")
        return {"run": run["id"], "cases": cases, "cause_counts": doc["cause_counts"]}
    production = Path(doc["artifacts"]["production"]).parent
    if run_path != production:
        return None
    groups = defaultdict(list)
    for row in doc["rows"]:
        if not row["comparison"]["recorded_production"]:
            groups[row["class"], row["reason"], row["operation"]].append(row["id"])
    if (doc["artifacts"]["candidate_sha256"] != run["binary_sha256"]
            or len(doc["rows"]) != run["selected"]
            or sum(map(len, groups.values())) != run["mismatch"]):
        raise ValueError(f"Publisher evidence differs from {run['id']}")
    return {"run": run["id"], "groups": [
        dict(category=c, reason=r, operation=o, ids=ids) for (c, r, o), ids in groups.items()
    ]}


def collect(plan, previous):
    result = dict(previous.get("failure_evidence", {}))
    for name, key, filename, loader in (
        ("official", "official_runs", "report.json", official),
        ("replay", "replay_runs", "ledger.jsonl", replay),
    ):
        if not plan[key]:
            continue
        run = plan[key][-1]
        # Preserve the last available run on machines without local QA artifacts.
        if (result.get(name, {}).get("run") == run["id"]
                and (name != "official" or "cause_counts" in result[name])):
            continue
        match = re.search(r"(?:^|\s)(\.\./\.agent-scratch/fhirsmith-next/runs/[\w./-]+)", run["evidence"])
        if match:
            path = Path(__file__).resolve().parents[1] / match[1] / filename
            if path.is_file():
                result[name] = loader(run, path)
    for name, key in (("official", "r5_official_runs"), ("replay", "r5_replay_runs")):
        if plan[key] and (evidence := published_r5_evidence(plan[key][-1], name)):
            result.setdefault("r5", {})[name] = evidence
    return result
