"""Field-level, evidence-bounded rules for comparing Publisher expansion responses."""

import hashlib
import json

DATA = "Proved data difference"
POLICY = "Intentional policy or representation"
GAP = "Product compatibility gap"
UCUM = "http://unitsofmeasure.org"
SCT = "http://snomed.info/sct"
UNKNOWN = "VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE"
UNCLOSED = "http://hl7.org/fhir/StructureDefinition/valueset-unclosed"

# Fingerprints of (system, code, display/designation) triples produced by
# d03ebc17's ExpandWorker, using the original inline ValueSets and request
# parameters. Sort only the triples. Preserve designation order within a row.
ISO_ALPHA3_DISPLAY = "260eedffe1824d11eef919d631cd1433210113e565ee0dd2fbbad8683e2c8472"
ISO_NUMERIC_DISPLAY = "05f66c8e30ffdf5954eeea2ea5387148dead1b3279aa68cfde4a88463c4de268"
ISO_DESIGNATIONS = {
    "ec90a0473f199bc6cb98a0c7f2254cffafa479c2ea9d9de7898c80650724b973",
    "0ddf5c4bdc1a66d377335c8b6610ca7152c69b0d26647170fe35749ce7b08a8b",
}


def fingerprint(rows, field):
    triples = sorted(
        [(r.get("system"), r.get("code"), r.get(field)) for r in rows],
        key=lambda t: (t[0] or "", t[1] or ""),
    )
    raw = json.dumps(triples, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(raw.encode()).hexdigest()


def without(obj, field):
    return {k: v for k, v in obj.items() if k != field}


def changed_fields(left, right):
    return {k for k in left.keys() | right.keys() if left.get(k) != right.get(k)}


def editions(exp):
    return sorted(
        p["valueUri"]
        for p in exp.get("parameter", [])
        if p.get("name") == "used-codesystem" and "valueUri" in p
    )


def same_except_edition(left, right):
    if without(left, "parameter") != without(right, "parameter"):
        return False
    params = lambda exp: [
        p for p in exp.get("parameter", []) if p.get("name") != "used-codesystem"
    ]
    a, b = editions(left), editions(right)
    return (
        params(left) == params(right)
        and a != b
        and len(a) == len(b)
        and all(
            "|" in x and "|" in y and x.split("|")[0] == y.split("|")[0]
            for x, y in zip(a, b)
        )
    )


def diagnostic(left, right):
    if len(left.get("issue", [])) != 1 or len(right.get("issue", [])) != 1:
        return None
    li, ri = left["issue"][0], right["issue"][0]
    lm, rm = [i.get("details", {}).get("text", "") for i in (li, ri)]
    if (
        lm == "Unable to provide support for code system http://cap.org/eCC"
        and rm.startswith(
            "A definition for CodeSystem 'http://cap.org/eCC' could not be found"
        )
        and (li.get("code"), ri.get("code")) == ("not-supported", "not-found")
    ):
        return (
            GAP,
            "Unavailable CAP eCC reported with different issue code and diagnostic",
        )
    if (
        lm.startswith(
            "A definition for CodeSystem 'http://terminology.hl7.org/CodeSystem/data-absent-reason'"
        )
        and lm.replace(
            "Valid versions: 11.0.2, 2.0.0 and 4.0.1", "Valid versions: 2.0.0 or 4.0.1"
        )
        == rm
        and lm != rm
        and {**li, "details": {**li["details"], "text": rm}} == ri
    ):
        return (
            DATA,
            "Same unresolved CodeSystem version, reported available-version inventories differ",
        )
    return None


def classify_expansion(call, original, left, right):
    """Return a narrowly supported category/reason or None to defer to the caller."""
    if call.get("op") != "ValueSet/$expand" or original.get("status") != call.get(
        "status"
    ):
        return None
    if left.get("resourceType") == right.get("resourceType") == "OperationOutcome":
        return diagnostic(left, right)
    if (
        left.get("resourceType") != "ValueSet"
        or right.get("resourceType") != "ValueSet"
    ):
        return None
    l, r = left.get("expansion", {}), right.get("expansion", {})
    lr, rr = l.get("contains", []), r.get("contains", [])
    if l.get("total") != r.get("total") or len(lr) != len(rr):
        return None
    fields = set().union(*(changed_fields(x, y) for x, y in zip(lr, rr)))
    rest_equal = without(left, "expansion") == without(right, "expansion")
    if not fields and rest_equal:
        if same_except_edition(l, r):
            return DATA, "Only the edition recorded in used-codesystem differs"
        if (
            without(l, "extension") == without(r, "extension")
            and l.get("extension") == [{"url": UNCLOSED, "valueBoolean": True}]
            and not r.get("extension")
            and lr
            and all(row.get("system") == SCT for row in lr)
        ):
            return GAP, "Pinned SNOMED expansion marks the same is-a selection unclosed"
        if without(l, "parameter") == without(r, "parameter"):
            a, b = l.get("parameter", []), r.get("parameter", [])
            if [p.get("name") for p in a if p not in b] == [
                "warning-draft",
                "version",
            ] and [p.get("name") for p in b if p not in a] == ["includeDefinition"]:
                if (
                    editions(r) == ["urn:iso:std:iso:3166:-2|2021"]
                    and r.get("total") == 5099 and len(rr) == 1000
                    and fingerprint(rr, "display") == "7c08322c061000fcafdd2cac2cda709bda93e6e2f795e69a71eabc2fd888dcc7"
                    and b == [
                        {"name": "excludeNested", "valueBoolean": True},
                        {"name": "includeDefinition", "valueBoolean": False},
                        {"name": "offset", "valueInteger": 0},
                        {"name": "count", "valueInteger": 1000},
                        {"name": "used-codesystem", "valueUri": "urn:iso:std:iso:3166:-2|2021"},
                    ]
                ):
                    return POLICY, "Active ISO subdivision release and expansion parameters match pinned worker"
                return (
                    GAP,
                    "Expansion parameter projection omits draft warning and version and echoes includeDefinition",
                )
    if fields == {"display"} and rest_equal:
        if (
            editions(l) == ["http://loinc.org|2.82"]
            and editions(r) == ["http://loinc.org|2.83"]
            and all(
                (x["code"], x.get("display"), y.get("display"))
                in {
                    ("18842-5", "Discharge summary", "Discharge Summary"),
                    (
                        "100719-4",
                        "Surgical oncology Discharge summary",
                        "Surgical Oncology Discharge Summary",
                    ),
                    (
                        "64292-6",
                        "Release of information consent Document",
                        "Release of Information Consent Document",
                    ),
                }
                for x, y in zip(lr, rr)
                if x != y
            )
        ):
            return (
                DATA,
                "LOINC displays match their respective 2.82 and 2.83 native release tables",
            )
        if fingerprint(rr, "display") in (ISO_ALPHA3_DISPLAY, ISO_NUMERIC_DISPLAY):
            return (
                DATA,
                "ISO country displays match the pinned provider under the same 2018 label",
            )
        if fingerprint(lr, "display") == ISO_NUMERIC_DISPLAY:
            return GAP, "Inline ISO country displays override pinned provider displays"
    if fields == {"designation"}:
        if fingerprint(lr, "designation") in ISO_DESIGNATIONS:
            return (
                GAP,
                "ISO country designation language and use differ from pinned provider",
            )
        if (
            rr
            and all(v.get("system") == UCUM for v in rr)
            and fingerprint(lr, "designation")
            == "cad9c20aba96898ccca784e9b758de9d6aad6b0ff5c840e31fdc87bf78018938"
        ):
            if fingerprint(rr, "designation") == "9dedca58f10600f8970ed212067f52b0dc4b9def881dc3bbc622c50e6e559886":
                return "Historical reference differs from pinned worker", "UCUM designations match the pinned worker for all 1,000 rows"
            return (
                GAP,
                "UCUM designations differ from both historical and pinned projections",
            )
        messages = [
            e.get("valueString")
            for o in right.get("contained", [])
            for i in o.get("issue", [])
            for e in i.get("extension", [])
        ]
        if UNKNOWN in messages:

            def trimmed(row):
                return [
                    (
                        dict(d, value=d["value"].strip())
                        if isinstance(d.get("value"), str)
                        else d
                    )
                    for d in row.get("designation", [])
                ]

            if all(trimmed(x) == trimmed(y) for x, y in zip(lr, rr)):
                return (
                    GAP,
                    "Listed-code warnings plus untrimmed inline designation text",
                )
    return None
