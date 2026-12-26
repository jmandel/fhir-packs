"""Pure-core FHIR terminology normalization, aspect comparison, and traffic diffing.

Shared across:
  - tools/gate/replay_cmp.py
  - tools/ig_dual_run.py
  - tools/ig_3way_sweep.py
  - tools/publisher_dual_run.py
  - tools/schema_validate_outputs.py
"""

from __future__ import annotations

import collections
import json
import os
import re
import urllib.parse
from collections.abc import Iterator
from pathlib import Path
from typing import Any

VOLATILE_KEYS = frozenset(
    {"timestamp", "identifier", "id", "meta", "date", "lastUpdated"}
)
UUID_RE = re.compile(
    r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}"
)
HOST_RE = re.compile(r"127\.0\.0\.1:\d+")
USEC_RE = re.compile(r"in \d+ microseconds")


def norm_str(text: str, *, ig_dir: Path | str | None = None) -> str:
    """Normalize ephemeral UUIDs, loopback host:port, and timing microseconds."""
    if ig_dir is not None:
        text = text.replace(str(ig_dir), "<IG>")
    text = UUID_RE.sub("<uuid>", text)
    text = HOST_RE.sub("HOST", text)
    text = USEC_RE.sub("in N microseconds", text)
    return text


def strip_volatile(x: Any) -> Any:
    """Recursively drop volatile FHIR metadata/narrative fields and normalize strings."""
    if isinstance(x, dict):
        return {
            k: strip_volatile(v)
            for k, v in x.items()
            if k not in VOLATILE_KEYS
            and not (
                k == "text"
                and "resourceType" in x
                and isinstance(v, dict)
                and "div" in v
            )
        }
    if isinstance(x, list):
        return [strip_volatile(v) for v in x]
    if isinstance(x, str):
        return norm_str(x)
    return x


def canon(x: Any) -> str:
    """Canonical sorted-key JSON representation after `strip_volatile`."""
    return json.dumps(strip_volatile(x), sort_keys=True)


def expansion_rows(exp: dict[str, Any]) -> list[tuple[int, dict[str, Any]]]:
    """Flatten a FHIR `ValueSet.expansion` tree into `(depth, row_without_contains)` pairs."""
    out: list[tuple[int, dict[str, Any]]] = []

    def walk(cs: Any, depth: int) -> None:
        for c in cs or []:
            out.append((depth, {k: v for k, v in c.items() if k != "contains"}))
            walk(c.get("contains"), depth + 1)

    walk(exp.get("contains"), 0)
    return out


_CodeKey = tuple[str | None, str | None, str | None]


def _occurrences(keys: list[_CodeKey]) -> Iterator[tuple[_CodeKey, int]]:
    """Pair the nth occurrence of each code in traversal order, even across branches."""
    seen = collections.Counter()
    for key in keys:
        seen[key] += 1
        yield key, seen[key]


def _remaining_fields(obj: dict[str, Any], handled: set[str]) -> str:
    return canon({k: v for k, v in obj.items() if k not in handled})


def _expansion_aspects(
    ea: dict[str, Any], eb: dict[str, Any], check_param_order: bool
) -> list[str]:
    d: list[str] = []
    if ea.get("total") != eb.get("total"):
        d.append("total")
    ra, rb = expansion_rows(ea), expansion_rows(eb)

    def key(r: dict[str, Any]) -> _CodeKey:
        return r.get("system"), r.get("version"), r.get("code")

    ka = [key(r) for _, r in ra]
    kb = [key(r) for _, r in rb]
    if collections.Counter(ka) != collections.Counter(kb):
        d.append("codes")
    elif ka != kb:
        d.append("order")
    elif [x for x, _ in ra] != [x for x, _ in rb]:
        d.append("nesting")
    right_rows = {k: row for k, (_, row) in zip(_occurrences(kb), rb)}
    pairs = [
        (row, right_rows[k])
        for k, (_, row) in zip(_occurrences(ka), ra)
        if k in right_rows
    ]
    row_fields = {
        "system",
        "version",
        "code",
        "display",
        "designation",
        "property",
        "extension",
        "inactive",
        "abstract",
    }
    for f, fn in (
        ("display", lambda r: r.get("display")),
        ("designations", lambda r: canon(r.get("designation", []))),
        (
            "properties",
            lambda r: canon([r.get("property", []), r.get("extension", [])]),
        ),
        ("flags", lambda r: (r.get("inactive"), r.get("abstract"))),
        ("contains-fields", lambda r: _remaining_fields(r, row_fields)),
    ):
        if any(fn(left) != fn(right) for left, right in pairs):
            d.append(f)
    pa = sorted(canon(p) for p in ea.get("parameter", []))
    pb = sorted(canon(p) for p in eb.get("parameter", []))
    if pa != pb:
        d.append("params")
    elif check_param_order and canon(ea.get("parameter", [])) != canon(
        eb.get("parameter", [])
    ):
        d.append("param-order")
    if canon(ea.get("extension", [])) != canon(eb.get("extension", [])):
        d.append("expansion-ext")
    if canon(ea.get("property")) != canon(eb.get("property")):
        d.append("expansion-property")
    expansion_fields = {
        "total",
        "offset",
        "contains",
        "parameter",
        "extension",
        "property",
    }
    if _remaining_fields(ea, expansion_fields) != _remaining_fields(
        eb, expansion_fields
    ):
        d.append("expansion-fields")
    if ea.get("offset") != eb.get("offset"):
        d.append("offset")
    return d


def body_aspects(
    ba: Any,
    bb: Any,
    *,
    check_param_order: bool = False,
    recurse_bundles: bool = False,
    has_prior_diffs: bool = False,
) -> list[str]:
    """Compare two parsed FHIR response bodies and return coarse difference aspects."""
    d: list[str] = []
    if not isinstance(ba, dict) or not isinstance(bb, dict):
        if canon(ba) != canon(bb):
            d.append("body")
        return d
    if ba.get("resourceType") != bb.get("resourceType"):
        d.append("type")
        return d
    rt = ba.get("resourceType")
    if rt in ("CapabilityStatement", "TerminologyCapabilities"):
        if canon(ba) != canon(bb):
            d.append(rt)
        return d
    if rt == "ValueSet" and ("expansion" in ba or "expansion" in bb):
        ea, eb = ba.get("expansion"), bb.get("expansion")
        if isinstance(ea, dict) and isinstance(eb, dict):
            d.extend(_expansion_aspects(ea, eb, check_param_order))
        elif ("expansion" in ba) != ("expansion" in bb) or canon(ea) != canon(eb):
            d.append("expansion")
        if _remaining_fields(ba, {"expansion"}) != _remaining_fields(bb, {"expansion"}):
            d.append("vs-fields")
    elif rt == "Parameters":
        def canon_param(p: dict[str, Any]) -> str:
            # Tolerate non-semantic OperationOutcome.issue ordering inside Parameters `issues`
            # (all issue objects must still match strictly as a multiset).
            if (
                p.get("name") == "issues"
                and isinstance(p.get("resource"), dict)
                and p["resource"].get("resourceType") == "OperationOutcome"
                and isinstance(p["resource"].get("issue"), list)
            ):
                oo = dict(p["resource"])
                oo["issue"] = sorted(
                    (strip_volatile(iss) for iss in oo["issue"]),
                    key=lambda item: json.dumps(item, sort_keys=True),
                )
                return canon({**p, "resource": oo})
            return canon(p)

        def byname(j: dict[str, Any]) -> dict[str, list[str]]:
            out: dict[str, list[str]] = {}
            for p in j.get("parameter", []):
                if p.get("name") == "diagnostics":
                    continue
                out.setdefault(p.get("name"), []).append(canon_param(p))
            return out

        na, nb = byname(ba), byname(bb)
        for k in sorted(set(na) | set(nb), key=str):
            if na.get(k) != nb.get(k):
                d.append("param:" + str(k))
        if (
            check_param_order
            and not has_prior_diffs
            and not d
            and [
                p.get("name")
                for p in ba.get("parameter", [])
                if p.get("name") != "diagnostics"
            ]
            != [
                p.get("name")
                for p in bb.get("parameter", [])
                if p.get("name") != "diagnostics"
            ]
        ):
            d.append("param-order")
    elif recurse_bundles and rt == "Bundle":
        ea = ba.get("entry") or []
        eb = bb.get("entry") or []
        if len(ea) != len(eb):
            d.append("bundle-len")
        else:
            sub_aspects: set[str] = set()
            for x, y in zip(ea, eb):
                sx = (x.get("response") or {}).get("status")
                sy = (y.get("response") or {}).get("status")
                if sx != sy:
                    sub_aspects.add("entry-status")
                for a in body_aspects(
                    x.get("resource"),
                    y.get("resource"),
                    check_param_order=check_param_order,
                    recurse_bundles=recurse_bundles,
                ):
                    sub_aspects.add(f"entry:{a}")
            d.extend(sorted(sub_aspects))
    elif rt == "OperationOutcome":
        # Tolerate volatile per-call timing diagnostics in `OperationOutcome.issue[*].diagnostics`
        # (e.g. FHIRsmith 1.2.4 `"0ms tx-op\n24ms start working..."` on 422 too-costly),
        # matching how `Parameters.parameter[name=diagnostics]` is ignored.
        def norm_oo(oo: dict[str, Any]) -> dict[str, Any]:
            out = dict(oo)
            if isinstance(out.get("issue"), list):
                out["issue"] = [
                    {k: v for k, v in iss.items() if k != "diagnostics"}
                    if isinstance(iss, dict)
                    else iss
                    for iss in out["issue"]
                ]
            return out

        if canon(norm_oo(ba)) != canon(norm_oo(bb)):
            d.append("body")
    elif canon(ba) != canon(bb):
        d.append("body")
    return d


def response_aspects(
    a: dict[str, Any],
    b: dict[str, Any],
    *,
    body_key: str = "resp_body",
    check_param_order: bool = False,
    recurse_bundles: bool = False,
) -> list[str]:
    """Compare two HTTP call records (`status` + parsed response body) by aspect."""
    d: list[str] = []
    if a["status"] != b["status"]:
        d.append("status")
    ba = a.get(body_key)
    bb = b.get(body_key)
    d.extend(
        body_aspects(
            ba,
            bb,
            check_param_order=check_param_order,
            recurse_bundles=recurse_bundles,
            has_prior_diffs=bool(d),
        )
    )
    return d


def norm_req_path(path: str) -> str:
    """Normalize query parameters in a TX request path (sorting params and masking cache-id)."""
    parsed = urllib.parse.urlsplit(path)
    qs = urllib.parse.parse_qsl(parsed.query, keep_blank_values=True)
    norm_qs = [(k, "<uuid>" if k == "cache-id" else norm_str(v)) for k, v in qs]
    norm_qs.sort()
    q = urllib.parse.urlencode(norm_qs)
    return f"{parsed.path}?{q}" if q else parsed.path


def norm_req_body(body: Any) -> Any:
    """Normalize a TX request body (masking `cache-id` in Parameters and Bundle entries)."""
    if isinstance(body, dict) and body.get("resourceType") == "Parameters":
        params = []
        for p in body.get("parameter", []):
            p2 = dict(p)
            if p2.get("name") == "cache-id":
                for vk in list(p2.keys()):
                    if vk.startswith("value"):
                        p2[vk] = "<uuid>"
            params.append(strip_volatile(p2))
        return {"resourceType": "Parameters", "parameter": params}
    if isinstance(body, dict) and body.get("resourceType") == "Bundle":
        entries = []
        for e in body.get("entry", []):
            e2 = dict(e)
            if "resource" in e2:
                e2["resource"] = norm_req_body(e2["resource"])
            entries.append(strip_volatile(e2))
        return {"resourceType": "Bundle", "type": body.get("type"), "entry": entries}
    return strip_volatile(body)


def request_signature(rec: dict[str, Any]) -> str:
    """Deterministic pairing signature for a proxied HTTP TX request."""
    sig = {
        "method": rec["method"],
        "path": norm_req_path(rec["path"]),
        "body": norm_req_body(rec["req_body"]),
    }
    return json.dumps(sig, sort_keys=True)


def classify_tx_op(rec: dict[str, Any]) -> str:
    """Classify a proxied HTTP TX request into a canonical operation label."""
    method = rec["method"]
    parsed = urllib.parse.urlsplit(rec["path"])
    path = parsed.path
    qs = dict(urllib.parse.parse_qsl(parsed.query))
    body = rec.get("req_body")
    if path.endswith("/metadata"):
        if qs.get("mode") == "terminology":
            return "metadata?mode=terminology"
        return "metadata"
    if "$expand" in path:
        return "ValueSet/$expand"
    if "$lookup" in path:
        return "CodeSystem/$lookup"
    if "ValueSet/$validate-code" in path:
        return "ValueSet/$validate-code"
    if "CodeSystem/$validate-code" in path:
        return "CodeSystem/$validate-code"
    if "$batch-validate-code" in path:
        return "$batch-validate-code"
    if "$translate" in path:
        return "ConceptMap/$translate"
    if "$subsumes" in path:
        return "CodeSystem/$subsumes"
    if method == "POST" and isinstance(body, dict) and body.get("resourceType") == "Bundle":
        entries = body.get("entry") or []
        sub_urls = {
            (e.get("request") or {}).get("url", "").split("?")[0] for e in entries
        }
        if any("$validate-code" in u for u in sub_urls):
            return "batch($validate-code)"
        return "batch(other)"
    if "/ValueSet" in path:
        return f"ValueSet {method}"
    if "/CodeSystem" in path:
        return f"CodeSystem {method}"
    if "/ConceptMap" in path:
        return f"ConceptMap {method}"
    return f"{method} {path}"


def compact_body(body: Any, *, max_bytes: int = 24000, preview_len: int = 2000) -> Any:
    """Truncate oversized JSON bodies (especially large `tx-resource` payloads) for reports."""
    raw = json.dumps(body)
    if len(raw) <= max_bytes:
        return body
    if isinstance(body, dict) and body.get("resourceType") == "Parameters":
        trimmed = []
        for p in body.get("parameter", []):
            if p.get("name") == "tx-resource":
                res = p.get("resource") or {}
                trimmed.append(
                    {
                        "name": "tx-resource",
                        "_truncated": f"{res.get('resourceType')} url={res.get('url')} version={res.get('version')}",
                    }
                )
            else:
                trimmed.append(p)
        out = {"resourceType": "Parameters", "parameter": trimmed}
        if len(json.dumps(out)) <= max_bytes:
            return out
    return {"_truncated_preview": raw[:preview_len], "_full_len": len(raw)}


def brief_req_summary(
    rec: dict[str, Any],
    *,
    include_op: bool = False,
    tx_resource_mode: str = "summaries",
) -> dict[str, Any]:
    """Compact summary of a proxied TX request suitable for JSON diff reports."""
    body = rec.get("req_body")
    summary: dict[str, Any] = {"seq": rec["seq"]}
    if include_op:
        summary["op"] = classify_tx_op(rec)
    summary["method"] = rec["method"]
    summary["path"] = norm_req_path(rec["path"])
    summary["status"] = rec["status"]
    if isinstance(body, dict) and body.get("resourceType") == "Parameters":
        params: dict[str, Any] = {}
        tx_res_count = 0
        tx_res_summaries: list[str] = []
        for p in body.get("parameter", []):
            name = p.get("name", "")
            if name == "tx-resource":
                tx_res_count += 1
                r = p.get("resource") or {}
                tx_res_summaries.append(
                    f"{r.get('resourceType')}:{r.get('url')}|{r.get('version') or ''}"
                )
                continue
            if name == "cache-id":
                continue
            for k, v in p.items():
                if k != "name":
                    params.setdefault(name, []).append(v)
        if tx_resource_mode == "count" and tx_res_count:
            params["tx-resource-count"] = tx_res_count
        elif tx_resource_mode != "count" and tx_res_summaries:
            params["tx-resources"] = tx_res_summaries
        summary["params"] = params
    elif isinstance(body, dict) and body.get("resourceType") == "Bundle":
        summary["bundle_entries"] = len(body.get("entry") or [])
    return summary


# ---------------------------------------------------------------------------
# Validator OperationOutcome Parsing & Diffing
# ---------------------------------------------------------------------------


def _oo_file_label(oo: dict[str, Any], fallback: str, *, key_mode: str = "basename") -> str:
    for ext in oo.get("extension") or []:
        if ext.get("url", "").endswith("operationoutcome-file"):
            val = ext.get("valueString") or ""
            if val:
                if key_mode == "abspath":
                    return os.path.abspath(val)
                if key_mode == "raw":
                    return str(val)
                return Path(val).name
    if key_mode == "abspath" and fallback:
        return os.path.abspath(fallback)
    return fallback


def parse_validator_outcomes_doc(
    data: dict[str, Any],
    *,
    key_mode: str = "basename",
    single_fallback: str = "single",
) -> dict[str, list[dict[str, Any]]]:
    """Pure parser for HL7 `validator_cli.jar` Bundle/OperationOutcome JSON documents."""
    outcomes: dict[str, list[dict[str, Any]]] = {}

    def extract_issues(oo: dict[str, Any]) -> list[dict[str, Any]]:
        out: list[dict[str, Any]] = []
        for iss in oo.get("issue") or []:
            msg_id = ""
            for ext in iss.get("extension") or []:
                if ext.get("url", "").endswith("operationoutcome-message-id"):
                    msg_id = ext.get("valueString") or ext.get("valueCode") or ""
                    break
            details_text = (iss.get("details") or {}).get("text") or ""
            diagnostics = iss.get("diagnostics") or ""
            expr = iss.get("expression") or []
            if isinstance(expr, str):
                expr = [expr]
            loc = iss.get("location") or []
            if isinstance(loc, str):
                loc = [loc]
            out.append(
                {
                    "severity": iss.get("severity") or "",
                    "code": iss.get("code") or "",
                    "message_id": msg_id,
                    "details_text": details_text,
                    "diagnostics": diagnostics,
                    "norm_text": norm_str(details_text),
                    "expression": list(expr),
                    "location": list(loc),
                }
            )
        return out

    rt = data.get("resourceType")
    if rt == "Bundle":
        for idx, entry in enumerate(data.get("entry") or []):
            res = entry.get("resource") or {}
            if res.get("resourceType") == "OperationOutcome":
                label = _oo_file_label(res, f"entry-{idx}", key_mode=key_mode)
                outcomes[label] = extract_issues(res)
    elif rt == "OperationOutcome":
        label = _oo_file_label(data, single_fallback, key_mode=key_mode)
        outcomes[label] = extract_issues(data)
    else:
        raise ValueError(f"Unexpected validator output resourceType: {rt}")
    return outcomes


def parse_validator_outcomes(
    output_json: Path | str | dict[str, Any],
    *,
    key_mode: str = "basename",
    single_fallback: str = "single",
) -> dict[str, list[dict[str, Any]]]:
    """Parse HL7 validator output from a JSON path or already-decoded dict."""
    if isinstance(output_json, dict):
        data = output_json
    else:
        data = json.loads(Path(output_json).read_text(encoding="utf-8"))
    return parse_validator_outcomes_doc(
        data, key_mode=key_mode, single_fallback=single_fallback
    )


def _issue_key(
    iss: dict[str, Any], *, include_message_id: bool = False
) -> tuple[Any, ...]:
    if include_message_id:
        return (
            iss["severity"],
            iss["code"],
            iss.get("message_id", ""),
            iss["norm_text"],
            tuple(iss["expression"]),
        )
    return (
        iss["severity"],
        iss["code"],
        iss["norm_text"],
        tuple(iss["expression"]),
    )


def diff_outcomes(
    cand_oo: dict[str, list[dict[str, Any]]],
    ref_oo: dict[str, list[dict[str, Any]]],
    cand_label: str = "rust",
    ref_label: str = "js",
    *,
    max_diff_resources: int | None = None,
    include_message_id: bool = False,
) -> dict[str, Any]:
    """Multiset-diff normalized validator OperationOutcomes per resource file."""
    all_files = sorted(set(cand_oo) | set(ref_oo))
    equal_resources = 0
    differing_resources: list[dict[str, Any]] = []
    sev_cand: collections.Counter[str] = collections.Counter()
    sev_ref: collections.Counter[str] = collections.Counter()
    total_issue_diffs = 0

    def fmt_only(counter: collections.Counter[tuple[Any, ...]]) -> list[dict[str, Any]]:
        rows: list[dict[str, Any]] = []
        for k, cnt in sorted(counter.items()):
            for _ in range(cnt):
                if include_message_id:
                    rows.append(
                        {
                            "severity": k[0],
                            "code": k[1],
                            "message_id": k[2],
                            "text": k[3],
                            "expression": list(k[4]),
                        }
                    )
                else:
                    rows.append(
                        {
                            "severity": k[0],
                            "code": k[1],
                            "text": k[2],
                            "expression": list(k[3]),
                        }
                    )
        return rows

    for fname in all_files:
        c_list = cand_oo.get(fname, [])
        r_list = ref_oo.get(fname, [])
        for iss in c_list:
            sev_cand[iss["severity"]] += 1
        for iss in r_list:
            sev_ref[iss["severity"]] += 1

        c_ctr = collections.Counter(
            _issue_key(x, include_message_id=include_message_id) for x in c_list
        )
        r_ctr = collections.Counter(
            _issue_key(x, include_message_id=include_message_id) for x in r_list
        )
        if c_ctr == r_ctr:
            equal_resources += 1
            continue

        c_only = fmt_only(c_ctr - r_ctr)
        r_only = fmt_only(r_ctr - c_ctr)
        total_issue_diffs += len(c_only) + len(r_only)
        if max_diff_resources is None or len(differing_resources) < max_diff_resources:
            differing_resources.append(
                {
                    "file": fname,
                    f"{cand_label}_issue_count": len(c_list),
                    f"{ref_label}_issue_count": len(r_list),
                    f"{cand_label}_only": c_only,
                    f"{ref_label}_only": r_only,
                }
            )

    return {
        "total_resources": len(all_files),
        "equal_resources": equal_resources,
        "differing_resource_count": len(all_files) - equal_resources,
        "total_issue_diffs": total_issue_diffs,
        f"{cand_label}_issue_totals": dict(sev_cand),
        f"{ref_label}_issue_totals": dict(sev_ref),
        "differing_resources": differing_resources,
    }


def diff_tx_traffic(
    cand_recs: list[dict[str, Any]],
    ref_recs: list[dict[str, Any]],
    cand_label: str = "rust",
    ref_label: str = "js",
    *,
    max_stored_diffs: int | None = None,
    max_only_reqs: int | None = None,
    compact_bodies: bool = False,
    compact_max_bytes: int = 24000,
    compact_preview_len: int = 2000,
    include_req_body: bool = False,
    recurse_bundles: bool = False,
    op_classifier: str = "method_path",
    tx_resource_mode: str = "summaries",
) -> dict[str, Any]:
    """Pair proxied TX requests by normalized signature and diff responses by aspect."""
    c_by_sig: dict[str, list[dict[str, Any]]] = collections.defaultdict(list)
    r_by_sig: dict[str, list[dict[str, Any]]] = collections.defaultdict(list)
    for c in cand_recs:
        c_by_sig[request_signature(c)].append(c)
    for r in ref_recs:
        r_by_sig[request_signature(r)].append(r)

    all_sigs = list(
        dict.fromkeys(
            [request_signature(c) for c in cand_recs]
            + [request_signature(r) for r in ref_recs]
        )
    )

    def _op_key(rec: dict[str, Any]) -> str:
        if op_classifier == "tx_op":
            return classify_tx_op(rec)
        return f"{rec['method']} {norm_req_path(rec['path']).split('?')[0]}"

    def _maybe_compact(body: Any) -> Any:
        if not compact_bodies:
            return body
        return compact_body(
            body, max_bytes=compact_max_bytes, preview_len=compact_preview_len
        )

    paired_equal = 0
    paired_metadata_only = 0
    paired_functional_diff_total = 0
    paired_functional_diffs: list[dict[str, Any]] = []
    cand_only_total = 0
    ref_only_total = 0
    cand_only_reqs: list[dict[str, Any]] = []
    ref_only_reqs: list[dict[str, Any]] = []
    aspect_counts: collections.Counter[str] = collections.Counter()
    op_counts_cand: collections.Counter[str] = collections.Counter(
        _op_key(c) for c in cand_recs
    )
    op_counts_ref: collections.Counter[str] = collections.Counter(
        _op_key(r) for r in ref_recs
    )
    diff_by_op: collections.Counter[str] = collections.Counter()

    include_op = op_classifier == "tx_op"

    for sig in all_sigs:
        cl = c_by_sig.get(sig, [])
        rl = r_by_sig.get(sig, [])
        n_pair = min(len(cl), len(rl))
        for i in range(n_pair):
            ca, rb = cl[i], rl[i]
            asp = response_aspects(ca, rb, recurse_bundles=recurse_bundles)
            if not asp:
                paired_equal += 1
                aspect_counts["equal"] += 1
            elif set(asp) <= {"CapabilityStatement", "TerminologyCapabilities"}:
                paired_metadata_only += 1
                aspect_counts[",".join(asp)] += 1
            else:
                paired_functional_diff_total += 1
                aspect_counts[",".join(asp)] += 1
                diff_by_op[_op_key(ca)] += 1
                if max_stored_diffs is None or len(paired_functional_diffs) < max_stored_diffs:
                    entry: dict[str, Any] = {
                        "request": brief_req_summary(
                            ca, include_op=include_op, tx_resource_mode=tx_resource_mode
                        ),
                    }
                    if include_req_body:
                        entry["req_body"] = _maybe_compact(ca.get("req_body"))
                    entry.update(
                        {
                            "aspects": asp,
                            f"{cand_label}_status": ca["status"],
                            f"{ref_label}_status": rb["status"],
                            f"{cand_label}_body": _maybe_compact(ca["resp_body"]),
                            f"{ref_label}_body": _maybe_compact(rb["resp_body"]),
                        }
                    )
                    paired_functional_diffs.append(entry)
        for ca in cl[n_pair:]:
            cand_only_total += 1
            if max_only_reqs is None or len(cand_only_reqs) < max_only_reqs:
                cand_only_reqs.append(
                    {
                        "request": brief_req_summary(
                            ca, include_op=include_op, tx_resource_mode=tx_resource_mode
                        ),
                        f"{cand_label}_body": _maybe_compact(ca["resp_body"]),
                    }
                )
        for rb in rl[n_pair:]:
            ref_only_total += 1
            if max_only_reqs is None or len(ref_only_reqs) < max_only_reqs:
                ref_only_reqs.append(
                    {
                        "request": brief_req_summary(
                            rb, include_op=include_op, tx_resource_mode=tx_resource_mode
                        ),
                        f"{ref_label}_body": _maybe_compact(rb["resp_body"]),
                    }
                )

    return {
        f"{cand_label}_call_count": len(cand_recs),
        f"{ref_label}_call_count": len(ref_recs),
        "paired_equal": paired_equal,
        "paired_metadata_only": paired_metadata_only,
        "paired_functional_diff_count": paired_functional_diff_total,
        f"{cand_label}_only_req_count": cand_only_total,
        f"{ref_label}_only_req_count": ref_only_total,
        "aspect_counts": dict(aspect_counts),
        "diff_by_op": dict(sorted(diff_by_op.items())),
        f"{cand_label}_ops": dict(op_counts_cand.most_common()),
        f"{ref_label}_ops": dict(op_counts_ref.most_common()),
        "functional_diffs": paired_functional_diffs,
        f"{cand_label}_only_requests": cand_only_reqs,
        f"{ref_label}_only_requests": ref_only_reqs,
    }
