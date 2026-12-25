#!/usr/bin/env python3
"""Attribute each R4 Publisher call and optionally emit an auditable JSONL ledger."""

import argparse
from collections import Counter, defaultdict
import copy
import json
import hashlib
from pathlib import Path
import re
from urllib.parse import urlsplit, urljoin

from expansion_differences import classify_expansion
from validation_differences import classify_validation, batch_entry_evidence
from replay_r4_report import (
    batch_entries,
    canonical,
    ndjson,
    result_flag,
    strict_body,
    without_validation_trace,
    comparison_verdict,
    add_tolerances,
)


def compact(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def parameters(resource):
    grouped = defaultdict(list)
    for item in resource.get("parameter", []):
        grouped[item.get("name", "")].append(item)
    return grouped


def value(resource, name):
    for item in resource.get("parameter", []):
        if item.get("name") == name:
            return next((v for k, v in item.items() if k.startswith("value")), None)
    return None


def differing(left, right):
    return sorted(k for k in left.keys() | right.keys() if left.get(k) != right.get(k))


def diagnostic(resource):
    if resource.get("resourceType") == "OperationOutcome":
        return " / ".join(
            i.get("details", {}).get("text", "") for i in resource.get("issue", [])
        )
    return value(resource, "message") or ""


def edition(resource):
    found = re.search(r"http://snomed\.info/sct/\d+/version/\d+", diagnostic(resource))
    return value(resource, "version") or (found.group(0) if found else None)


def later_edition_recognizes(left, right):
    a, b = edition(left), edition(right)
    return (
        a
        and b
        and a.rsplit("/", 1)[0] == b.rsplit("/", 1)[0]
        and a.rsplit("/", 1)[-1] < b.rsplit("/", 1)[-1]
        and "Unknown code '" in diagnostic(left)
        and result_flag(left) is False
        and result_flag(right) is True
    )


def identities(expansion):
    items = []

    def walk(rows, parent):
        for row in rows:
            key = (row.get("system"), row.get("version"), row.get("code"))
            items.append((parent, key))
            walk(row.get("contains", []), (*parent, key))

    walk(expansion.get("contains", []), ())
    return items


def bundle_ids(resource):
    return [
        (
            e.get("resource", {}).get("url"),
            e.get("resource", {}).get("version"),
            e.get("resource", {}).get("id"),
        )
        for e in resource.get("entry", [])
    ]


def drop_origins(bundle):
    stripped = copy.deepcopy(bundle)
    for link in stripped.get("link", []):
        url = urlsplit(link["url"])
        link["url"] = url._replace(scheme="", netloc="").geturl()
    return stripped


DATA = "Proved data difference"
POLICY = "Intentional policy or representation"
REPLAY = "Replay transformation"
GAP = "Product compatibility gap"
OPEN = "Unresolved"
CURRENT = "Historical reference differs from current FHIRsmith"


def used_systems(exp):
    return {
        p["valueUri"]
        for p in exp.get("parameter", [])
        if p.get("name") == "used-codesystem" and p.get("valueUri")
    }


def request_value_set(original):
    body = original.get("req_body")
    if isinstance(body, dict):
        return next(
            (
                p.get("resource", {})
                for p in body.get("parameter", [])
                if p.get("name") == "valueSet"
            ),
            {},
        )
    return {}


def expansion_selection(original, left, right):
    l, r = left["expansion"], right["expansion"]
    a, b = identities(l), identities(r)
    sys = used_systems(l)
    vs = request_value_set(original)
    inc = vs.get("compose", {}).get("include", [])
    filters = inc[0].get("filter", []) if len(inc) == 1 else []
    if (
        sys != used_systems(r)
        and sys
        and used_systems(r)
        and {s.split("|")[0] for s in sys} == {s.split("|")[0] for s in used_systems(r)}
    ):
        if Counter(a) != Counter(b):
            return DATA, "Different bound edition and returned expansion membership"
        if (
            a == b
            and l.get("contains") == r.get("contains")
            and l.get("total") == r.get("total")
        ):
            return DATA, "Same rows and total with a different used CodeSystem edition"
    if (
        a != b
        and sys
        == used_systems(r)
        == {
            "http://snomed.info/sct|http://snomed.info/sct/900000000000207008/version/20250201"
        }
        and len(filters) == 1
    ):
        f = filters[0]
        # These complete selections were independently enumerated by both engines.
        totals = {
            ("descendent-of", "404684003"): 124411,
            ("descendent-of", "243796009"): 5004,
            ("is-a", "442083009"): 37543,
        }
        if (
            f.get("property") == "concept"
            and totals.get((f.get("op"), f.get("value"))) == r.get("total")
            and len(a) == len(b) == 1000
        ):
            return (
                POLICY,
                "Different first page of the same verified complete SNOMED selection",
            )
        if (
            f == {"property": "concept", "op": "is-a", "value": "260419006"}
            and l.get("total") == r.get("total") == 277
            and Counter(k for _, k in a) == Counter(k for _, k in b)
            and all(not path for path, _ in a)
        ):
            return POLICY, "Flat reference versus verified active SNOMED parent links"
    if (
        l.get("total") == 0
        and not a
        and b
        and sys == used_systems(r) == {"http://unitsofmeasure.org|2.2"}
        and any(
            e.get("url", "").endswith("valueset-unclosed") and e.get("valueBoolean")
            for e in r.get("extension", [])
        )
    ):
        return (
            POLICY,
            "UCUM grammar exposes common units in an explicitly unclosed expansion",
        )
    if l.get("total") is None and isinstance(r.get("total"), int) and a == b and a:
        return (
            POLICY,
            "Exact total returned with the same page identities; historical total omitted",
        )
    return None


# SHA-256 of each complete issue array from FHIRsmith d03ebc17. The Dutch
# worker ran against the native 20260930 edition. CAP eCC was unavailable.
PINNED_ERRORS = {
    ("ValueSet/$expand", 400, "4af4f8075c934ff182059560bc3520593878c730613935fa8e48fa76ed30d3bd"):
        "Unknown SNOMED filter concept rejected with the pinned expansion issue",
    ("ValueSet/$validate-code", 422, "074c354c7bff5bf5f296c51ccf86919a53972954203c47ef0def187d7fe21024"):
        "Unsupported SNOMED operand rejected during preparation with the pinned validation issue",
    ("ValueSet/$expand", 422, "c69a36116baafe1e738392de8f229a99b9a00cd4866ffcc70a904c3aade20945"):
        "Unavailable CAP eCC rejected with the pinned provider-resolution issue",
}


def classify(c, orig, left, right, candidate_url):
    op = c["op"]
    lt, rt = left.get("resourceType"), right.get("resourceType")
    lm, rm = diagnostic(left), diagnostic(right)
    lf, rf = result_flag(left), result_flag(right)
    if "was never issued by this server" in lm and "cache" in lm:
        return REPLAY, "Historical cache rejection versus a replay-issued session"
    if op == "metadata" and lt == rt and c["status"] == orig["status"] == 200:
        if lt == "CapabilityStatement" and left.get("rest") != right.get("rest"):
            return "Service capability difference", "Instance metadata and advertised REST capabilities differ"
        if lt == "TerminologyCapabilities" and left.get("codeSystem") != right.get("codeSystem"):
            return "Service capability difference", "Terminology catalogs and advertised capabilities differ"
    if lt == rt == "OperationOutcome" and right.get("issue"):
        issue_digest = hashlib.sha256(compact(right["issue"]).encode()).hexdigest()
        reason = PINNED_ERRORS.get((op, c["status"], issue_digest))
        if reason:
            return "Historical reference differs from pinned worker", reason
    if narrowed := classify_expansion(c, orig, left, right):
        return narrowed
    if lt == rt == "Bundle":
        # Some historical versionless CodeSystems explicitly serialized a null
        # primitive. Require navigation, local instance IDs and all other fields
        # to agree before attributing the complete difference to that omission.
        versionless = copy.deepcopy(left)
        removed = False
        for entry in versionless.get("entry", []):
            resource = entry.get("resource", {})
            if resource.get("resourceType") == "CodeSystem" and resource.get("version", "") is None:
                del resource["version"]
                removed = True
        if removed and strict_body(versionless, op, orig["url"]) == strict_body(right, op, candidate_url):
            return POLICY, "Historical versionless search entry serialized an explicit null version"
        if drop_origins(left) == drop_origins(right):
            return POLICY, "Bundle link origin only"
        if bundle_ids(left) != bundle_ids(right):
            if left.get("total") == right.get("total") == 1:
                return DATA, "Search resource identity or version differs"
            return DATA, "Search catalogue membership differs"
        l, r = drop_origins(left), drop_origins(right)
        for e in l.get("entry", []):
            e.pop("fullUrl", None)
        if l == r:
            return GAP, "Search entry fullUrl omitted; resource body matches"
        return OPEN, "Same search identities, different Bundle content"
    if lt == rt == "Parameters" and op.endswith(("/$validate-code", "/$batch-validate-code")):
        a, b = without_validation_trace(left), without_validation_trace(right)
        if (a != left or b != right) and compact(a) == compact(b):
            return POLICY, "Only the historic timestamped validation execution trace differs"
    if narrowed := classify_validation(orig, left, right):
        return narrowed
    if op.endswith("/read") and lt in ("CodeSystem", "ValueSet") and c["status"] == 404:
        return GAP, "Historical logical resource ID cannot be read"
    if lt == "Parameters" and rt == "Parameters":
        if op.endswith("/$batch-validate-code"):
            le, re_ = batch_entries(left), batch_entries(right)
            if len(le) != len(re_):
                return GAP, "Batch result count differs"
            changed = [
                (a, b) for a, b in zip(le, re_) if result_flag(a) != result_flag(b)
            ]
            if changed and all(later_edition_recognizes(a, b) for a, b in changed):
                return (
                    OPEN,
                    "Different editions explain the changed batch decisions; further body fields lack paired evidence",
                )
            if changed:
                return OPEN, "Batch contains a changed validation decision"
            return OPEN, "Batch entry details or enclosing Parameters differ"
        if lf != rf:
            if later_edition_recognizes(left, right):
                return (
                    DATA,
                    "Earlier edition rejected a code recognized in a later edition",
                )
            entries = value((orig.get("req_body") or {}), "codeableConcept") or {}
            if (
                lf is False
                and rf is True
                and len(entries.get("coding", [])) > 1
                and "could not be found" in lm
            ):
                return POLICY, "Valid companion coding survives an unavailable system"
            return OPEN, "Single validation decision differs"
        lp, rp = parameters(left), parameters(right)
        diffs = differing(lp, rp)
        if not diffs:
            return GAP, "Parameters order only"
        if diffs == ["codeableConcept"]:

            def trim_versions(ps):
                v = copy.deepcopy(ps["codeableConcept"])
                for p in v:
                    for coding in p.get("valueCodeableConcept", {}).get("coding", []):
                        coding.pop("version", None)
                return v

            if trim_versions(lp) == trim_versions(rp):
                return (
                    GAP,
                    "Only nested coding versions differ, with possible parameter reordering",
                )
        if diffs == ["version"]:
            return (
                DATA if value(left, "version") and value(right, "version") else GAP
            ), "Returned version differs"
        if "version" in diffs and value(left, "version") and value(right, "version"):
            return (
                OPEN,
                "Reported editions differ; additional projection differences are unattributed",
            )
        if diffs == ["display"]:
            return OPEN, "Display differs at the same reported edition"
        if diffs and set(diffs) <= {
            "issues",
            "message",
            "x-caused-by-unknown-system",
            "x-unknown-system",
            "diagnostics",
        }:
            return GAP, "Diagnostic content or structure differs"
        return OPEN, "Validation projection differs beyond diagnostics"
    if lt == rt == "ValueSet":
        if observed := expansion_selection(orig, left, right):
            return observed
        l, r = left.get("expansion", {}), right.get("expansion", {})
        lk, rk = identities(l), identities(r)
        if Counter(lk) != Counter(rk):
            # The pinned CountryCodeFactoryProvider's regex filter enumerates
            # this exact code set; its published version string is still 2018.
            if rk and all(
                not parent and key[0] == "urn:iso:std:iso:3166" for parent, key in rk
            ):
                codes = sorted(key[2] for _, key in rk)
                digest = hashlib.sha256("\n".join(codes).encode()).hexdigest()
                prior = {key[2] for _, key in lk}
                if (
                    digest
                    == "f222d77d637a62e27c2feed4fea017430fd664e8fa7366bf744fd2f329332d40"
                    and len(prior) in (249, 291)
                    and prior < set(codes)
                ):
                    return (
                        DATA,
                        "Pinned ISO alpha-2 provider includes additional former, reserved or user-assigned codes",
                    )
            return OPEN, "Returned expansion identities, versions or nesting differ"
        issue_ids = {
            ext.get("valueString")
            for obj in right.get("contained", [])
            for issue in obj.get("issue", [])
            for ext in issue.get("extension", [])
        }
        if (
            lk == rk
            and l.get("total") == r.get("total")
            and "VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE" in issue_ids
        ):
            if l.get("contains") == r.get("contains"):
                return (
                    POLICY,
                    "Unknown listed-code warnings added; expansion rows and total match",
                )
            return OPEN, "Unknown listed-code warnings and different member projections"
        if lk != rk:
            return GAP, "Expansion order differs for the same identities and nesting"
        if l.get("total") != r.get("total"):
            return OPEN, "Returned identities agree but total differs"
        if l.get("contains") != r.get("contains"):
            return OPEN, "Returned identities agree but member projections differ"
        return OPEN, "Expansion rows and total agree, other ValueSet fields differ"
    if (
        'The filter "concept in 41000147108" is not understood or supported' in lm
        or lm == "The SNOMED CT Concept 41000147108 is not known"
    ):
        # With errors_for_invalid_codes false (the replay manifest's default), an include
        # whose concept filter names an unknown code selects nothing, with a warning, as
        # FHIRsmith does with errorsForInvalidCodes false; tx.fhir.org answered IKNL #6
        # that way and #7 with the same 422 on 2026-11-20 (docs/history/OFFICIAL-SUITE-FAILURES.md,
        # Task 77). The recording (and the older JS oracle) rejected the filter.
        if op == "ValueSet/$expand" and rt == "ValueSet" and "VALUESET_EXPANSION_FILTER_UNKNOWN_CODE" in compact(right):
            # Since task 78 the dropped include's code system is reported (used-codesystem),
            # as on tx.fhir.org, which names Dutch 20260930 where the replay manifest's
            # module default is 20240930.
            if any(p.get("name") == "used-codesystem" for p in right.get("expansion", {}).get("parameter", [])):
                return CURRENT, "Unknown SNOMED concept-in operand warned, with used-codesystem, as current FHIRsmith does"
            return GAP, "Unknown SNOMED concept-in operand warned as current FHIRsmith does; used-codesystem not reported for the dropped include"
        if op == "ValueSet/$expand" and rt == "OperationOutcome" and "41000147108" not in rm:
            return CURRENT, "Unknown SNOMED concept-in operand warned as current FHIRsmith does; a later include then fails, as on tx.fhir.org"
        return GAP, "SNOMED concept-in filter accepted despite unresolved operand"
    if lt == rt == "OperationOutcome":
        return GAP if lm == rm else OPEN, (
            "Same error message with different issue structure"
            if lm == rm
            else "Diagnostic message or failure cause differs"
        )
    if lt == "ValueSet" and rt == "OperationOutcome":
        if ("The value set includes the code '" in rm or "refers to a code that is not in the code system" in rm) and "can't be expanded" in rm:
            # Only with errors_for_invalid_codes true, as FHIRsmith with errorsForInvalidCodes
            # true; the default (false) leaves the code out with a warning.
            return POLICY, "Rejects an expansion on an unknown listed or filter code (errors_for_invalid_codes true)"
        if "Required supplement" in rm:
            used = {
                p.get("valueUri")
                for p in left["expansion"].get("parameter", [])
                if p["name"] == "used-codesystem"
            }
            if (
                "be-cs-ereferral-snomed-designation" in rm
                and "http://snomed.info/sct|http://snomed.info/sct/900000000000207008/version/20250201"
                in used
            ):
                return (
                    POLICY,
                    "Belgian-pinned supplement rejected against International edition",
                )
            return OPEN, "Required supplement rejected for the selected edition"
        missing_import = "https://www.ehealth.fgov.be/standards/fhir/terminology/ValueSet/be-vs-pss-qsi-indication"
        if (
            c["src"] == "inami.fhir.be.ereferral@release-3.0.0~hl7-be#116"
            and c["status"] == 422 and left["expansion"].get("total") == 5291
            and len(left["expansion"].get("contains", [])) == 1000
            and rm == f"include[0].valueSet {missing_import}: A definition for the value Set '{missing_import}' could not be found"
        ):
            return REPLAY, "Truncated Belgian upload; restored session reproduces total and every ordered page row"
        if "Unknown ValueSet" in rm:
            if any(url in rm for url in orig.get("_skipped_uploads", ())):
                return (
                    REPLAY,
                    "Imported ValueSet supplied in an earlier skipped upload to the same session",
                )
            return OPEN, "Imported ValueSet unavailable"
        if "definition for CodeSystem" in rm and "could not be found" in rm:
            if "'urn:ietf:rfc:3986'" in rm and any(
                key[0] == "urn:ietf:rfc:3986"
                for _, key in identities(left["expansion"])
            ):
                return (
                    GAP,
                    "RFC 3986 provider required by captured expansion is outside installed scope",
                )
            return OPEN, "Expansion lacks a provider used by the recording"
    if rt == "ValueSet" and "too many codes to display" in lm:
        return (
            POLICY,
            "Explicit finite page served despite historical total-size ceiling",
        )
    if rt == "ValueSet" and "has a grammar" in lm:
        return POLICY, "Explicit page of an unclosed grammar expansion"
    if 'filter "' in lm and "not understood or supported" in lm:
        return OPEN, "Prepare-time rejection versus per-code validation"
    return OPEN, "Operation status or resource type changes"


def details(op, left, right):
    lt, rt = left.get("resourceType"), right.get("resourceType")
    out = {"resource_types": [lt, rt], "top_level_fields": differing(left, right)}
    if op == "metadata" and lt == rt == "CapabilityStatement":
        def operations(body):
            return {f"{r['type']}/${operation['name']}" for rest in body.get("rest", [])
                    for r in rest.get("resource", []) for operation in r.get("operation", [])}
        a, b = operations(left), operations(right)
        out["resource_operations"] = {"reference_only": sorted(a-b), "candidate_only": sorted(b-a)}
    if op == "metadata" and lt == rt == "TerminologyCapabilities":
        a, b = ({cs.get("uri") for cs in body.get("codeSystem", []) if cs.get("uri")} for body in (left, right))
        out["system_inventory"] = {"reference": len(a), "candidate": len(b), "shared": len(a & b)}
    if lt == rt == "Parameters":
        out["parameter_names_differing"] = differing(
            parameters(left), parameters(right)
        )
        out["parameter_order_equal"] = [
            p.get("name") for p in left.get("parameter", [])
        ] == [p.get("name") for p in right.get("parameter", [])]
    if lt == rt == "ValueSet":
        l, r = left.get("expansion", {}), right.get("expansion", {})
        out["expansion_fields"] = differing(l, r)
        out["totals"] = [l.get("total"), r.get("total")]
        out["returned_counts"] = [len(identities(l)), len(identities(r))]
    if lt == rt == "Bundle":
        out["totals"] = [left.get("total"), right.get("total")]
        out["entries"] = [bundle_ids(left), bundle_ids(right)]
    if op.endswith("/$batch-validate-code"):
        le, re_ = batch_entries(left), batch_entries(right)
        out["entry_counts"] = [len(le), len(re_)]
        out["changed_decision_editions"] = [
            [i, edition(a), edition(b)]
            for i, (a, b) in enumerate(zip(le, re_))
            if result_flag(a) != result_flag(b)
        ]
        out["entries_with_different_body"] = [
            i for i, (a, b) in enumerate(zip(le, re_)) if a != b
        ]
        out["decisions"] = [
            [i, result_flag(a), result_flag(re_[i]) if i < len(re_) else None]
            for i, a in enumerate(le)
            if isinstance(result_flag(a), bool)
        ]
    else:
        out["decisions"] = (
            [[0, result_flag(left), result_flag(right)]]
            if isinstance(result_flag(left), bool)
            else []
        )
    for key, obj in [("reference", left), ("candidate", right)]:
        msg = diagnostic(obj)
        if msg:
            out[key + "_diagnostic"] = msg[:360]
        if ver := edition(obj):
            out[key + "_version"] = ver
    return out


def adjudicate(run, transcripts, builds, tolerances=()):
    target = json.loads((run / "meta.json").read_text())["target"]
    originals = {}
    skipped_uploads = defaultdict(set)
    for name in builds.read_text().splitlines():
        if name.strip():
            for o in ndjson(
                transcripts / (name.strip().replace("/", "_") + ".ndjson.gz")
            ):
                cache = (o["bid"], (o.get("req_headers") or {}).get("x-cache-id"))
                if cache[1]:
                    o["_skipped_uploads"] = tuple(skipped_uploads[cache])
                    raw = o.get("req_body")
                    if o.get("req_truncated") and isinstance(raw, str):
                        for match in re.finditer(
                            r'"name"\s*:\s*"tx-resource"\s*,\s*"resource"\s*:\s*\{\s*"resourceType"\s*:\s*"ValueSet"',
                            raw,
                        ):
                            url = re.search(
                                r'"url"\s*:\s*"(https?://[^"]+)"',
                                raw[match.end() : match.end() + 1200],
                            )
                            if url:
                                skipped_uploads[cache].add(url.group(1))
                originals[f"{o['bid']}#{o['seq']}"] = o
    bodies = {r["n"]: r["body"] for r in ndjson(run / "responses.ndjson.gz")}
    for c in ndjson(run / "results.ndjson"):
        rec = {"id": c["src"], "n": c["n"], "operation": c["op"]}
        if "skip" in c:
            yield {**rec, "outcome": "skipped", "reason": c["skip"]}
            continue
        o = originals[c["src"]]
        rec.update(
            status=[o["status"], c["status"]], harness_notes=c.get("notes") or []
        )
        a, d = o.get("resp_body"), bodies.get(c["n"])
        missing = []
        if o.get("resp_truncated"):
            missing.append("truncated reference body")
        if not isinstance(a, dict):
            missing.append("unavailable reference JSON object")
        if not isinstance(d, dict):
            missing.append("unavailable candidate JSON object")
        if missing:
            yield {**rec, "outcome": "body unavailable", "reason": "; ".join(missing)}
            continue
        candidate_url = urljoin(target, c["path"])
        verdict, tags = comparison_verdict(
            a,
            d,
            c["op"],
            o["url"],
            o["status"] == c["status"],
            tolerances,
            candidate_url=candidate_url,
            original=o,
        )
        a, d = canonical(a, c["op"]), canonical(d, c["op"])
        evidence = details(c["op"], a, d)
        rec.update(outcome=verdict, comparison_rules=tags)
        if verdict == "match":
            yield {**rec, "decisions": evidence["decisions"]}
            continue
        if not c["op"].endswith("?search"):
            a, d = strict_body(a, c["op"], o["url"]), strict_body(
                d, c["op"], candidate_url
            )
        if c["op"].endswith("/$batch-validate-code"):
            evidence["batch_entry_comparison"] = dict(batch_entry_evidence(a, d))
        cat, reason = classify(c, o, a, d, candidate_url)
        impact = (
            "HTTP status"
            if o["status"] != c["status"]
            else (
                "decision"
                if any(x != y for _, x, y in evidence["decisions"])
                else "body only"
            )
        )
        yield {
            **rec,
            "impact": impact,
            "class": cat,
            "reason": reason,
            **evidence,
        }


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for name in ("run", "transcripts", "build_list"):
        ap.add_argument(name, type=Path)
    ap.add_argument(
        "--ledger",
        type=Path,
        help="One JSON object per input, including IDs and classified evidence",
    )
    add_tolerances(ap)
    args = ap.parse_args()
    rows = list(adjudicate(args.run, args.transcripts, args.build_list, args.tolerate))
    if args.ledger:
        with args.ledger.open("w") as out:
            for r in rows:
                out.write(compact(r) + "\n")
    counts = defaultdict(Counter)
    groups = defaultdict(list)
    for r in rows:
        counts[r["operation"]][r["outcome"]] += 1
        if r["outcome"] == "mismatch":
            groups[r["operation"], r["impact"], r["class"], r["reason"]].append(r["id"])
    print(
        "Operation | Strict match | Tolerated | Mismatch | Body unavailable | Skipped"
    )
    for op, c in sorted(counts.items()):
        print(
            op,
            *(
                c[key]
                for key in (
                    "match",
                    "tolerated",
                    "mismatch",
                    "body unavailable",
                    "skipped",
                )
            ),
            sep=" | ",
        )
    print(
        "\nOperation | Impact | Disposition | Observed difference | Calls | Example ID"
    )
    for key, ids in sorted(groups.items()):
        print(*key, len(ids), ids[0], sep=" | ")


if __name__ == "__main__":
    main()
