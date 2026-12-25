"""HTTP acceptance checks for the pinned, locally installed R4 round-one manifest."""

import argparse
import concurrent.futures
import gzip
import hashlib
import json
from pathlib import Path
import statistics
import time
from urllib.error import HTTPError
from urllib.parse import urlencode, urljoin
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
LOINC = "http://loinc.org"
SCT = "http://snomed.info/sct"


def search_paging(base, fetch):
    search_url = base + "/CodeSystem?" + urlencode({"url": SCT})
    whole = fetch("search unpaged", search_url)
    expected = whole["entry"]
    total = whole["total"]
    assert 2 <= total == len(expected), total
    assert all(entry["resource"]["url"] == SCT for entry in expected)
    versions = {entry["resource"].get("version") for entry in expected}
    assert {
        SCT + "/900000000000207008/version/20250201",
        SCT + "/731000124108/version/20250901",
    } <= versions, versions

    # Dereference the server-issued URL, including its external mount path.
    # EDQM is optional in the minimal round-one catalog and present in replay.
    required = ("urn:ietf:bcp:13", "urn:ietf:rfc:3986")
    for system in (*required, "http://standardterms.edqm.eu", "urn:oid:2.16.840.1.113883.6.238", "http://www.whocc.no/atc"):
        bundle = fetch("search by canonical", base + "/CodeSystem?" + urlencode({"url": system}))
        if system in required:
            assert bundle["total"] > 0, system
        entries = bundle.get("entry", [])
        assert len({entry["fullUrl"] for entry in entries}) == len(entries), system
        for entry in entries:
            stored = fetch("read emitted fullUrl", entry["fullUrl"])
            assert stored == entry["resource"], (system, stored.get("id"), stored.get("version"))
            if len(entries) > 1:
                by_id = fetch("search emitted logical ID", base + "/CodeSystem?" + urlencode({"_id": stored["id"]}))
                assert by_id["total"] == 1 and by_id["entry"][0] == entry, stored["id"]

    page_size = (total + 7) // 8
    last_index = (total - 1) // page_size * page_size

    def check_page(bundle, index):
        assert bundle["resourceType"] == "Bundle" and bundle["type"] == "searchset"
        assert bundle["total"] == total, (index, bundle["total"], total)
        assert bundle["entry"] == expected[index : index + page_size], (index, bundle["entry"])

    def links(bundle):
        by_relation = {link["relation"]: link["url"] for link in bundle["link"]}
        assert len(by_relation) == len(bundle["link"]), bundle["link"]
        return by_relation

    request_url = search_url + "&" + urlencode({"_count": page_size})
    page = fetch("search page", request_url)
    for index in range(0, total, page_size):
        check_page(page, index)
        relations = links(page)
        assert ("previous" in relations) == (index > 0), (index, relations)
        assert ("next" in relations) == (index + page_size < total), (index, relations)
        targets = {"self": index, "first": 0, "last": last_index, "previous": index - page_size}
        assert "self" in relations
        for relation, target in targets.items():
            if relation in relations:
                linked = fetch(
                    "search " + relation, urljoin(request_url, relations[relation])
                )
                check_page(linked, target)
        if "next" in relations:
            request_url = urljoin(request_url, relations["next"])
            page = fetch("search next", request_url)


def main(args):
    times = {}

    def fetch(label, url, body=None, session=None):
        encoded = json.dumps(body).encode() if body is not None else None
        start = time.perf_counter()
        request = Request(url, encoded, {"Content-Type": "application/fhir+json"})
        if session:
            request.add_header("X-Cache-Id", session)
        with urlopen(request, timeout=60) as response:
            assert response.headers.get_content_type() == "application/fhir+json"
            value = json.load(response)
        times.setdefault(label, []).append(1000 * (time.perf_counter() - start))
        return value

    def call(label, route, body=None, session=None):
        return fetch(label, args.base + "/" + route, body, session)

    search_paging(args.base, fetch)
    if args.search_only:
        print("Search Bundle paging passed")
        return

    def expand(label, **query):
        return call(label, "ValueSet/$expand?" + urlencode(query))["expansion"]

    def raw_slice(label, window, offset, count, start=0):
        page = window(offset, count)
        wider = window(start, max(100, offset + count - start))
        # Compare entire raw contains rows (including identity, returned version, display,
        # typed properties and designations). Never reorder the arrays or discard duplicates.
        assert (
            page.get("contains", [])
            == wider.get("contains", [])[offset - start : offset - start + count]
        ), (label, offset, count)
        if "total" in page and "total" in wider:
            assert page["total"] == wider["total"], (
                label,
                page["total"],
                wider["total"],
            )
        return page

    def parameters_window(label, params):
        fixed = [p for p in params if p["name"] not in ("offset", "count")]

        def fetch(offset, count):
            paging = [
                {"name": name, "valueInteger": value}
                for name, value in (("offset", offset), ("count", count))
            ]
            return call(
                label,
                "ValueSet/$expand",
                {"resourceType": "Parameters", "parameter": fixed + paging},
            )["expansion"]

        return fetch

    body = json.loads((ROOT / "examples/mixed-expand.json").read_text())
    page = call("mixed page", "ValueSet/$expand", body)["expansion"]
    assert page["total"] == 8
    assert [row["code"] for row in page["contains"]] == [
        "100150-2",
        "mg",
        "kg",
        "en-US",
    ]
    mixed = parameters_window("mixed boundaries", body["parameter"])
    for offset in range(10):
        raw_slice("mixed transitions", mixed, offset, 2)
    raw_slice("empty mixed page", mixed, 4, 0)
    # Request the cross-provider boundary directly, before obtaining either
    # neighboring page. The rest of the compose retains its duplicate and exclusion.
    # Compare complete rows against independently expanded clinical and procedural segments.
    compose = body["parameter"][0]["resource"]["compose"]
    clinical = {"system": LOINC, "version": "2.83"}
    tail = compose["include"][1:]
    def projected_window(clauses, exclusions):
        definition = {"resourceType": "ValueSet", "status": "active", "compose": {"include": clauses}}
        if exclusions:
            definition["compose"]["exclude"] = exclusions
        return parameters_window("deep mixed provider page", [
            {"name": "valueSet", "resource": definition},
            {"name": "excludeNested", "valueBoolean": True},
            {"name": "displayLanguage", "valueCode": "uz"},
            {"name": "includeDesignations", "valueBoolean": True},
            {"name": "property", "valueString": "STATUS"},
        ])
    clinical_total = 257266  # Independent full-release ordinal count for LOINC 2.83.
    across = projected_window([clinical, *tail], compose["exclude"])
    boundary = across(clinical_total - 2, 7)
    native = projected_window([clinical], [])(clinical_total - 2, 2)
    procedural = projected_window(tail, compose["exclude"])(0, 6)
    assert native["total"] == clinical_total and procedural["total"] == 6
    assert boundary["total"] == clinical_total + 6
    assert boundary["contains"] == native["contains"] + procedural["contains"][:5]
    assert across(clinical_total + 5, 4)["contains"] == procedural["contains"][5:]
    assert not across(clinical_total + 6, 1).get("contains")

    for vs, first in ((LOINC + "/vs", "LP266161-1"), (SCT + "?fhir_vs", "31692006")):
        page = expand(
            "deep ordinal", url=vs, count=50, offset=200000, excludeNested="true"
        )
        assert len(page["contains"]) == 50 and page["contains"][0]["code"] == first

        def whole(offset, count):
            return expand(
                "overlap", url=vs, offset=offset, count=count, excludeNested="true"
            )

        # The directly requested page arrived before any neighboring page.
        neighbor = raw_slice("deep first overlap", whole, 200000, 50, start=199977)
        assert page["contains"] == neighbor["contains"]
        raw_slice("50 before 0", whole, 50, 50)
        assert not expand("past end", url=vs, count=50, offset=2_000_000).get(
            "contains"
        )
        count = expand("count only", url=vs, count=0)
        assert count["total"] > 200000 and not count.get("contains")

    ref = json.loads((args.scratch / "engine-1116b/ts/main379.json").read_text())
    for word in ("glyukoza", "qon", "glucose"):
        page = expand(
            "localized text",
            url=LOINC + "/vs",
            displayLanguage="uz",
            filter=word,
            count=10,
        )
        got = [(row["code"], row["display"]) for row in page.get("contains", [])]
        want = [tuple(c[:2]) for c in ref[f"loinc {word} [uz]"]["main"]["codes"]]
        assert got == want, (word, got, want)

    def localized(offset, count):
        return expand(
            "localized overlap",
            url=LOINC + "/vs",
            displayLanguage="uz",
            filter="qon",
            offset=offset,
            count=count,
            excludeNested="true",
        )

    earlier = raw_slice("localized page", localized, 50, 50)
    mixed(1, 4)
    assert earlier.get("contains") == localized(50, 50).get("contains")

    # Native edition membership narrowed by an inline typed property. Codes below
    # are real members of the pinned edition. Add one absent code to the layer.
    keys = [
        r["code"]
        for r in expand(
            "layer fixture", url=LOINC + "/vs", count=101, excludeNested="true"
        )["contains"]
    ]
    layer = {
        "resourceType": "CodeSystem",
        "status": "active",
        "content": "supplement",
        "supplements": LOINC,
        "url": "urn:acceptance:cohort",
        "property": [{"code": "cohort", "type": "integer"}],
        "concept": [
            {"code": key, "property": [{"code": "cohort", "valueInteger": 7}]}
            for key in keys + ["absent-code"]
        ],
    }
    cohort = {
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [
                {
                    "system": LOINC,
                    "filter": [{"property": "cohort", "op": "=", "value": "7"}],
                }
            ]
        },
    }
    layered = parameters_window(
        "typed property overlap",
        [
            {"name": "valueSet", "resource": cohort},
            {"name": "tx-resource", "resource": layer},
            {"name": "useSupplement", "valueCanonical": layer["url"]},
            {"name": "excludeNested", "valueBoolean": True},
            {"name": "property", "valueCode": "cohort"},
        ],
    )
    for offset, count in ((50, 50), (49, 3), (100, 5), (104, 2), (0, 0)):
        part = raw_slice("property-filtered page", layered, offset, count)
        assert part.get("total", 101) == 101
    all_rows = layered(0, 150)["contains"]
    assert len(all_rows) == 101 and {r["code"] for r in all_rows} == set(keys)
    for row in all_rows:
        if args.base.rstrip("/").endswith("/r5"):
            assert any(prop.get("code") == "cohort" and prop.get("valueInteger") == 7
                       for prop in row.get("property", [])), row
        else:
            assert any(e.get("valueInteger") == 7 for group in row.get("extension", [])
                       for e in group.get("extension", [])), row

    # Upload the real pack under a private canonical; give one code a unique term
    # so a server-installed translation cannot accidentally satisfy the test.
    pack = json.loads((args.scratch / "suppdisk/loinc-supplement-uz.json").read_text())
    pack["url"] = "urn:acceptance:private-loinc-pack"
    marker = "mahalliybelgi"
    pack["concept"][0]["designation"][0]["value"] = marker
    pack["concept"][0]["designation"][0]["language"] = "uz-x-private"
    code = pack["concept"][0]["code"]
    route = "ValueSet/$expand"
    query = [
        {"name": name, kind: value}
        for name, kind, value in (
            ("url", "valueUri", LOINC + "/vs"),
            ("useSupplement", "valueCanonical", pack["url"]),
            ("displayLanguage", "valueCode", "uz-x-private"),
            ("filter", "valueString", marker),
            ("count", "valueInteger", 4),
        )
    ]

    def private(test, session, upload=False):
        params = query + ([{"name": "tx-resource", "resource": pack}] if upload else [])
        result = call(
            test, route, {"resourceType": "Parameters", "parameter": params}, session
        )
        assert [c["code"] for c in result["expansion"]["contains"]] == [code]
        assert result["expansion"]["contains"][0]["display"] == marker

    def start(sealed):
        response = call(
            "session start", "$cache-control?mode=start&sealed=" + str(sealed).lower()
        )
        return next(
            p["valueId"] for p in response["parameter"] if p["name"] == "cache-id"
        )

    def absent(session):
        try:
            private("missing layer", session)
        except HTTPError as exc:
            error = json.load(exc)
            assert exc.code == 422 and error["resourceType"] == "OperationOutcome"
        else:
            raise AssertionError("private layer escaped its scope")

    session = start(False)
    sealed = start(True)
    try:
        private("first private upload", session, True)
        for _ in range(3):
            private("warm private session", session)
        absent(sealed)
        private("sealed inline", sealed, True)
        absent(sealed)
        absent(None)
    finally:
        for sid in (session, sealed):
            call("session end", "$cache-control?mode=end", session=sid)

    replay = args.scratch / "engine-pr-draft/replay"
    with gzip.open(replay / "mix2000.ndjson.gz") as archive:
        row = json.loads(next(line for i, line in enumerate(archive, 1) if i == 1685))
    raw = row["body"]
    opioid = json.loads(raw) if isinstance(raw, str) else raw
    page = call("opioid imports", "ValueSet/$expand", opioid)["expansion"]
    codes = [c["code"] for c in page["contains"]]
    assert len(codes) == 1000 and len(set(codes)) == 1000
    digest = hashlib.sha256("\n".join(codes).encode()).hexdigest()
    assert (
        digest == "5c7679a4693d5eda2d4c289662d3da0a43eb6e630e7f0ac03a96f44b63ea2ca2"
    ), digest

    # Concurrent deep pages run alongside point queries on the same edition.
    def task(i):
        if i % 4 == 0:
            page = expand(
                "concurrent deep ordinal",
                url=LOINC + "/vs",
                count=25,
                offset=200000 + i,
            )
            assert len(page["contains"]) == 25
        else:
            route = "CodeSystem/$lookup?" + urlencode(
                {"system": LOINC, "code": "72287-6", "property": "STATUS"}
            )
            obj = call("concurrent lookup", route)
            assert any(
                p.get("valueString") == "Wound size panel"
                for p in obj["parameter"]
                if p["name"] == "display"
            )

    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(task, range(40)))
    for label, samples in times.items():
        print(
            f"{label:24} {len(samples):3} calls   median {statistics.median(samples):8.2f} ms   max {max(samples):8.2f} ms"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default="http://127.0.0.1:19730/r4")
    parser.add_argument("--scratch", type=Path, default=ROOT.parent / ".agent-scratch")
    parser.add_argument(
        "--search-only", action="store_true", help="Run only the search Bundle paging check"
    )
    main(parser.parse_args())
