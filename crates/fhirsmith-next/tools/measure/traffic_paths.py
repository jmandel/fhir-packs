"""Offline reproductions of costly tx requests. Never reads captured HTTP headers.

Run against a local R4 server with the editions and IGs in the accompanying report.
Use --upload to write just the reconstructed Publisher body for a separate replay.
"""

import argparse
import gzip
import hashlib
from http.client import HTTPConnection
import json
from pathlib import Path
import time
from urllib.parse import urlencode, quote

from run_matrix import loadavg, proc_memory


def medication_upload(package):
    """The three stored expansions and a Publisher envelope observed in the IG corpus."""
    resources = []
    for suffix in ("113762.1.4.1010.5", "113883.3.88.12.80.17", "113762.1.4.1010.4"):
        resources.append((package / f"ValueSet-2.16.840.1.{suffix}.json").read_bytes())
    items = [
        {
            "name": "system-version",
            "valueUri": "http://snomed.info/sct|http://snomed.info/sct/731000124108",
        },
        {"name": "defaultDisplayLanguage", "valueCode": "en"},
        {"name": "_limit", "valueInteger": 10000},
        {"name": "_incomplete", "valueBoolean": True},
        {"name": "count", "valueInteger": 1000},
        {"name": "offset", "valueInteger": 0},
        {"name": "excludeNested", "valueBoolean": True},
    ]
    # Insert compact package JSON directly to avoid another materialized concept tree.
    parts = [json.dumps(p, separators=(",", ":")).encode() for p in items]
    for name, raw in zip((b"tx-resource", b"tx-resource", b"valueSet"), resources):
        parts.append(b'{"name":"' + name + b'","resource":' + raw + b"}")
    return b'{"resourceType":"Parameters","parameter":[' + b",".join(parts) + b"]}"


def paths():
    for name in ("bad-version", "bad-version-html"):
        yield name, "CodeSystem/$lookup", dict(
            system="http://loinc.org", version="1011123970", code="LP111522-1"
        )
    yield "icd-search", "CodeSystem", dict(
        _format="json", url="http://hl7.org/fhir/sid/icd-10-cm"
    )
    yield "icd-read", "CodeSystem/tx-icd-10-cm", {}
    expand = "ValueSet/$expand"
    for text in ("PR", "blood", "URINE", "blood volume"):
        yield text, expand, dict(
            url="http://loinc.org/vs", filter=text, count=40 if " " in text else 25
        )
    expr = "<404684003:363713009=(<<17621005 OR <<281301001)"
    neq = expr.replace("=", "!=")
    minus = f"({expr}) MINUS ({neq})"
    both = f"({expr}) AND ({neq})"
    minus_disease = f"({minus}) MINUS <<64572001"
    for name, ecl, count in [
        ("simple", expr, 0),
        ("minus", minus, 0),
        ("minus-disease", minus_disease, 0),
        ("us-minus", minus_disease, 0),
        ("us-and", f"({minus_disease}) AND <<420134006", 0),
        ("minus-page", minus_disease, 40),
        ("and", both, 0),
        ("and-minus", f"({both}) MINUS <<64572001", 40),
        (
            "six-roots",
            f"({minus_disease}) AND (<<77386006 OR <<118185001 OR <<82423001 OR "
            "<<84229001 OR <<365949003 OR <<160245001)",
            40,
        ),
        ("disease", f"({minus}) AND <<64572001", 40),
    ]:
        edition = "/731000124108" if name.startswith("us-") else ""
        yield name, expand, dict(
            url=f"http://snomed.info/sct{edition}?fhir_vs=ecl/{ecl}", count=count
        )
    for text in ("blood sugar of high", "set silicone bond"):
        yield text, expand, dict(
            url="http://snomed.info/sct?fhir_vs=ecl/<<71388002 OR <<404684003 OR <<363787002",
            count=25,
            filter=text,
        )
    for name, url in [
        ("VSAC", "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1010.4"),
        (
            "IPS",
            "http://hl7.org/fhir/uv/ips/ValueSet/results-laboratory-pathology-observations-uv-ips",
        ),
        ("TW", "https://twcore.mohw.gov.tw/ig/twcore/ValueSet/laboratory-code-tw"),
    ]:
        yield name, expand, dict(url=url, count=1000)


def target(path, params):
    query = urlencode(params, quote_via=quote)
    return "/r4/" + path + ("?" + query if query else "")


def digest(value):
    return hashlib.sha256(
        json.dumps(value, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()


def describe(status, body):
    value = json.loads(body)
    result = dict(status=status, size=len(body), resource=value.get("resourceType"))
    if status != 200 or "issue" in value:
        issue = value.get("issue", [{}])[0]
        return result | dict(
            category="error",
            error=issue.get("code"),
            digest=digest(value),
            detail=issue.get("details", {}).get("text"),
        )
    if "expansion" in value:
        exp = value["expansion"]
        for key in ("identifier", "timestamp"):
            exp.pop(key, None)
        rows = exp.get("contains", [])
        keys = [(r.get("system"), r.get("code")) for r in rows]
        result.update(
            fields={k: digest(v) for k, v in value.items() if k != "expansion"}
            | {"expansion." + k: digest(v) for k, v in exp.items() if k != "contains"},
            total=exp.get("total"),
            rows=len(rows),
            ordered=digest(keys),
            members=digest(sorted(keys)),
            row_digest=digest(rows),
            category="full" if rows or exp.get("total") else "empty",
        )
    else:
        if value["resourceType"] == "Bundle":
            entries = value.get("entry", [])
            result.update(matches=len(entries), total=value.get("total"))
            value = entries[0]["resource"] if entries else {}
        concepts = value.get("concept", [])
        result.update(
            rows=len(concepts),
            row_digest=digest(concepts),
            category="full" if concepts else "empty",
        )
    return result | dict(digest=digest(value))


def request(conn, url, payload=None, cid=None, html=False):
    accept = (
        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
        if html
        else "application/fhir+json"
    )
    headers = {"Accept": accept}
    if payload is not None:
        headers["Content-Type"] = "application/fhir+json; fhirVersion=4.0;charset=UTF-8"
    if cid:
        headers["X-Cache-Id"] = cid
    start = time.monotonic()
    conn.request("POST" if payload is not None else "GET", url, payload, headers)
    res = conn.getresponse()
    body = res.read()
    return res.status, body, (time.monotonic() - start) * 1000


def session(conn):
    status, data, _ = request(
        conn,
        "/r4/$cache-control?mode=start",
        b'{"resourceType":"Parameters","parameter":[]}',
    )
    if status != 200:
        raise RuntimeError(f"cache start failed ({status})")
    return next(
        p["valueId"] for p in json.loads(data)["parameter"] if p["name"] == "cache-id"
    )


def interference(port, repeats=3):
    """One validation stream and at most one concurrent expansion, on separate connections."""
    from concurrent.futures import ThreadPoolExecutor
    from math import ceil
    from threading import Event

    validation = b'{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"718-7"}]}'
    light = HTTPConnection("127.0.0.1", port, timeout=30)
    heavy = HTTPConnection("127.0.0.1", port, timeout=30)
    expansions = {n: target(p, q) for n, p, q in paths() if n in ("PR", "minus-page")}
    expected = {}

    def validate():
        status, body, ms = request(light, "/r4/CodeSystem/$validate-code", validation)
        result = json.loads(body)
        if status != 200 or not any(
            p["name"] == "result" and p.get("valueBoolean") for p in result["parameter"]
        ):
            raise ValueError("unexpected validation result")
        check = digest(result)
        if expected.setdefault("validate", check) != check:
            raise ValueError("validation digest mismatch")
        return ms

    def expand(name):
        start = time.monotonic()
        status, body, _ = request(heavy, expansions[name])
        end = time.monotonic()
        result = describe(status, body)
        # Both of these implicit value sets get a fresh creation date.
        fields = result.get("fields", {})
        fields.pop("date", None)
        check = digest((result.get("row_digest"), fields))
        if (
            status != 200
            or not result.get("rows")
            or expected.setdefault(name, check) != check
        ):
            raise ValueError(f"unexpected expansion result for {name}")
        return start, end

    def load(stop):
        intervals = []
        while not stop.is_set():
            start, end = expand(("PR", "minus-page")[len(intervals) % 2])
            intervals.append((start, end))
            stop.wait(max(0, start + 1 / 28 - end))
        return intervals

    validate()
    for name in expansions:
        expand(name)
    with ThreadPoolExecutor(max_workers=1) as pool:
        for repeat in range(repeats):
            for loaded in (False, True) if repeat % 2 == 0 else (True, False):
                stop = Event()
                samples = []
                avg = loadavg()
                future = pool.submit(load, stop) if loaded else None
                try:
                    for _ in range(300):
                        start = time.monotonic()
                        ms = validate()
                        samples.append((start, ms))
                        time.sleep(max(0, start + 0.01 - time.monotonic()))
                finally:
                    stop.set()
                intervals = future.result() if future else []
                latencies = sorted(ms for _, ms in samples)
                overlaps = sum(
                    any(a <= s <= b for a, b in intervals) for s, _ in samples
                )
                print(
                    json.dumps(
                        dict(
                            case="overlap" if loaded else "alone",
                            repeat=repeat,
                            full=len(samples),
                            expansions=len(intervals),
                            started_during_expand=overlaps,
                            p99_ms=latencies[ceil(0.99 * len(samples)) - 1],
                            max_ms=max(latencies),
                            load=avg,
                            digests=expected,
                            samples=samples,
                            intervals=intervals,
                        )
                    ),
                    flush=True,
                )
    heavy.close()
    light.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--package",
        type=Path,
        default=Path.home() / ".fhir/packages/us.nlm.vsac#0.19.0/package",
    )
    parser.add_argument("--upload", type=Path)
    parser.add_argument("--port", type=int, default=19783)
    parser.add_argument("--pid", type=int)
    parser.add_argument("--only", nargs="+")
    parser.add_argument("--interference", action="store_true")
    args = parser.parse_args()
    if args.interference:
        interference(args.port)
        return
    if args.upload:
        with args.upload.open("xb") as out:
            out.write(medication_upload(args.package))
        return
    conn = HTTPConnection("127.0.0.1", args.port, timeout=60)
    for name, path, params in [*paths(), ("upload", "ValueSet/$expand", {})]:
        if args.only and name not in args.only:
            continue
        url = target(path, params)
        data = medication_upload(args.package) if name == "upload" else None
        cid = session(conn) if data else None
        load = loadavg()
        html = name == "bad-version-html"
        status, body, duration = request(conn, url, data, cid, html)
        row = dict(
            case=name,
            ms=duration,
            load=load,
            bytes_sent=len(data or b""),
            request=hashlib.sha256(url.encode() + (data or b"")).hexdigest(),
        )
        if args.pid:
            row.update(proc_memory(args.pid))
        if html and body.lstrip().startswith(b"<"):
            row.update(
                status=status,
                size=len(body),
                resource="markup",
                category="error" if status >= 400 else "full",
                digest=hashlib.sha256(body).hexdigest(),
            )
        else:
            row.update(describe(status, body))
        if name == "upload":
            row["gzip_bytes"] = len(gzip.compress(body, 6))
        print(json.dumps(row), flush=True)
        del body
    conn.close()


if __name__ == "__main__":
    main()
