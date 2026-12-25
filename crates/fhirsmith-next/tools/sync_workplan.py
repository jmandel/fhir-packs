"""Synchronize docs/history/workplan/WORKPLAN.json with the Markdown tracker and retain burndown history."""

import argparse
import hashlib
import json
import os
import re
import tempfile
from collections import Counter
from datetime import date, datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SECTIONS = {
    "In progress": "in_progress",
    "Open checks in priority order": "open",
    "Closed": "closed",
}
ISSUE = re.compile(r"- \[([ x])\] \*\*(TX-\d{3,}) · (.+)\*\*")
METRICS = ("strict", "mismatch", "tolerated", "no_body", "skipped", "newly_strict", "lost_strict")


def parse_plan(markdown):
    issues = {}
    series = {name: [] for name in ("replay_runs", "official_runs", "r5_replay_runs", "r5_official_runs")}
    section = None
    current = None
    for line in markdown.splitlines():
        if line.startswith("## "):
            section = line[3:]
            current = None
        elif line.startswith("- ["):
            match = ISSUE.fullmatch(line)
            if not match or section not in SECTIONS:
                raise ValueError(f"Invalid issue entry or section: {line}")
            checked, key, title = match.groups()
            status = SECTIONS[section]
            if key in issues or (checked == "x") != (status == "closed"):
                raise ValueError(f"Duplicate ID or checkbox inconsistent with section: {key}")
            current = {"title": title, "status": status}
            issues[key] = current
        elif current is not None and line.startswith("  - **Impact.** "):
            current["impact"] = line.removeprefix("  - **Impact.** ")
        elif current is not None and re.match(r"  - [*][*]20[0-9]{2}-", line):
            current.setdefault("notes", []).append(line.strip()[2:].replace("**", ""))
        elif current is not None and line.startswith("  - **Next check"):
            rest = line.removeprefix("  - **Next check").strip()
            if rest.startswith("** · "):
                owner, sep, check = rest.removeprefix("** · ").partition(" · ")
            else:
                owner, sep, check = rest.removeprefix("· ").partition(".** ")
            if not sep or not owner or not check:
                raise ValueError(f"Missing owner or next check: {line}")
            current.update(owner=owner.casefold(), next_check=check)
        elif current is not None and line.startswith("  - **Close when**"):
            current["close_when"] = line.removeprefix("  - **Close when**").lstrip(" ·")
        elif section in ("Integrated replay register", "R5 replay register") and line.startswith("| R") and not line.startswith("| Run "):
            r5 = section == "R5 replay register"
            runs = series["r5_replay_runs" if r5 else "replay_runs"]
            cells = [cell.strip() for cell in line.strip("|").split("|")]
            if len(cells) != 12:
                raise ValueError(f"Invalid replay row: {line}")
            key, day, digest = cells[:3]
            if (not re.fullmatch(r"R5-[1-9]\d*" if r5 else r"R[1-9]\d*", key) or any(r["id"] == key for r in runs)
                    or not re.fullmatch(r"[a-f0-9]{64}", digest)):
                raise ValueError(f"Invalid replay ID or binary digest: {key}")
            run = {"id": key, "date": date.fromisoformat(day).isoformat(), "binary_sha256": digest}
            for name, value in zip(METRICS, cells[3:10]):
                if value == "—" and name in ("newly_strict", "lost_strict"):
                    run[name] = None
                elif value.isascii() and value.isdecimal():
                    run[name] = int(value)
                else:
                    raise ValueError(f"Invalid {name} in {key}: {value}")
            run["comparable"] = run["strict"] + run["mismatch"] + run["tolerated"]
            run["selected"] = run["comparable"] + run["no_body"] + run["skipped"]
            run["flags"] = [] if cells[10] == "none" else cells[10].split(", ")
            run["evidence"] = cells[11]
            runs.append(run)
        elif section in ("Official suite history", "R5 official suite history") and line.startswith("| Q"):
            r5 = section == "R5 official suite history"
            official_runs = series["r5_official_runs" if r5 else "official_runs"]
            fields = [cell.strip() for cell in line.strip("|").split("|")]
            if len(fields) != 10 or not re.fullmatch(r"Q5-[1-9]\d*" if r5 else r"Q[1-9]\d*", fields[0]):
                raise ValueError(f"Invalid official suite run: {line}")
            key, day, profile = fields[:3]
            if any(run["id"] == key for run in official_runs):
                raise ValueError(f"Duplicate official suite run: {key}")
            run = {"id": key, "date": date.fromisoformat(day).isoformat(), "profile": profile}
            for metric, value in zip(("pass", "fail", "runner_error", "skipped", "newly_passing", "lost_passes"), fields[3:9]):
                if value == "—" and metric in ("newly_passing", "lost_passes"):
                    run[metric] = None
                elif value.isascii() and value.isdecimal():
                    run[metric] = int(value)
                else:
                    raise ValueError(f"Invalid {metric} in {key}: {value}")
            run["executed"] = run["pass"] + run["fail"] + run["runner_error"]
            run["evidence"] = fields[-1]
            official_runs.append(run)
    if not issues:
        raise ValueError("Workplan contains no issue entries")
    return issues, series


def totals_for(states):
    counts = Counter(states)
    totals = {key: counts[key] for key in SECTIONS.values()}
    totals.update(remaining=counts["open"] + counts["in_progress"], total=sum(counts.values()))
    return totals


def synchronize(markdown, previous, now):
    issues, series = parse_plan(markdown)
    if previous and previous.get("schema_version") != 1:
        raise ValueError("Unsupported workplan JSON schema")
    for name, runs in series.items():
        old_runs = previous.get(name, [])
        if runs[:len(old_runs)] != old_runs:
            raise ValueError(f"Published {name} rows changed. Append a corrected run with a new ID.")
    history = list(previous.get("history", []))
    # Reconstruct the inventory from events so a stale current view cannot erase history.
    status = {}
    for snapshot in history:
        for event in snapshot["changes"]:
            if status.get(event["id"]) != event["from"]:
                raise ValueError(f"Inconsistent history for {event['id']}")
            if event["to"] not in SECTIONS.values():
                raise ValueError(f"Unknown history status for {event['id']}")
            status[event["id"]] = event["to"]
        if totals_for(status.values()) != snapshot["counts"]:
            raise ValueError(f"History totals disagree with issue events at {snapshot['at']}")
    if removed := status.keys() - issues.keys():
        raise ValueError(f"Restore missing stable issue IDs: {', '.join(sorted(removed))}")
    totals = totals_for(issue["status"] for issue in issues.values())
    changes = [
        {"id": key, "from": status.get(key), "to": issues[key]["status"]}
        for key in sorted(issues) if issues[key]["status"] != status.get(key)
    ]
    if changes:
        history.append({"at": now, "kind": "update" if history else "baseline",
                        "counts": totals, "changes": changes})
    return {"schema_version": 1, "source_sha256": hashlib.sha256(markdown.encode()).hexdigest(),
            "counts": totals, "issues": dict(sorted(issues.items())), "history": history,
            **series}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="exit nonzero if JSON needs updating")
    args = parser.parse_args()
    output = ROOT / "docs/history/workplan/WORKPLAN.json"
    previous = json.loads(output.read_text()) if output.exists() else {}
    now = datetime.now(timezone.utc).isoformat(timespec="microseconds").replace("+00:00", "Z")
    try:
        updated = synchronize((ROOT / "docs/history/workplan/WORKPLAN.md").read_text(), previous, now)
        from workplan_evidence import collect
        updated["failure_evidence"] = collect(updated, previous)
    except ValueError as error:
        parser.exit(1, f"{error}\n")
    if updated == previous:
        return
    if args.check:
        parser.exit(1, "docs/history/workplan/WORKPLAN.json is stale. Run python3 tools/sync_workplan.py\n")
    with tempfile.NamedTemporaryFile(mode="w", dir=output.parent, delete=False) as stream:
        json.dump(updated, stream, indent=2, ensure_ascii=False)
        stream.write("\n")
    try:
        os.chmod(stream.name, 0o644)
        os.replace(stream.name, output)
    finally:
        Path(stream.name).unlink(missing_ok=True)


if __name__ == "__main__":
    main()
