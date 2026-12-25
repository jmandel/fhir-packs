"""Join serial IG Publisher replays to the original request and classify the observed top 5%."""

import argparse, collections, gzip, json, math, statistics
from pathlib import Path
from urllib.parse import parse_qsl, urlsplit

C = collections.Counter


def lines(path):
    f = gzip.open if path.suffix == ".gz" else open
    with f(path, "rt") as fp:
        for line in fp:
            yield json.loads(line)


def results(folder, release):
    return {
        r["src"]: r
        for r in lines(folder / release / "candidate/results.ndjson")
        if "wall_ms" in r
    }


def percentile(a, q):
    return sorted(a)[max(0, math.ceil(len(a) * q) - 1)]


def qstats(rows):
    if not rows:
        return None
    return {
        "n": len(rows),
        "median": statistics.median(rows),
        "p95": percentile(rows, 0.95),
        "max": max(rows),
        "sum": round(sum(rows), 3),
    }


def tails(d):
    cut = percentile([r["wall_ms"] for r in d.values()], 0.95)
    return cut, {k for k, r in d.items() if r["wall_ms"] >= cut}


def get_params(body):
    return {
        k: [
            next(
                (
                    v
                    for vk, v in item.items()
                    if vk == "resource" or vk.startswith("value")
                ),
                None,
            )
            for item in body.get("parameter", [])
            if item.get("name") == k
        ]
        for k in {p.get("name") for p in body.get("parameter", [])}
    }


def get_value(params, k, default=None):
    return params.get(k, [default])[0]


def setshape(v):
    c = v.get("compose") or {}
    clauses = [*c.get("include", []), *c.get("exclude", [])]
    feat = set()
    if any(x.get("concept") for x in clauses):
        feat.add("list")
    if any(x.get("filter") for x in clauses):
        feat.add("filter")
    if any(x.get("valueSet") for x in clauses):
        feat.add("imports")
    if any(
        x.get("system")
        and not (x.get("concept") or x.get("filter") or x.get("valueSet"))
        for x in clauses
    ):
        feat.add("whole-system")
    if not feat:
        feat.add("stored-expansion" if "expansion" in v else "no-compose")
    return (
        "+".join(sorted(feat)),
        sum(len(x.get("concept", [])) for x in clauses),
        sum(len(x.get("valueSet", [])) for x in clauses),
        len(c.get("exclude", [])),
        [x["system"] for x in clauses if "system" in x],
    )


def flatnum(x):
    return sum(1 + flatnum(r.get("contains", [])) for r in x)


def decorate(d, raw, response):
    body = raw.get("req_body") or {}
    if isinstance(body, str):
        body = json.loads(body)
    root = get_params(body)
    for k, v in parse_qsl(urlsplit(raw["url"]).query):
        root.setdefault(k, [v])
    sub = [get_params(s) for s in root.get("validation", []) if isinstance(s, dict)]
    params = sub or [root]
    vs = [v for p in params for v in p.get("valueSet", []) if isinstance(v, dict)]
    cc = [get_value(p, "codeableConcept") for p in params if "codeableConcept" in p]
    multi = sum(len(c.get("coding", [])) > 1 for c in cc)
    tx = [
        v
        for p in ([root, *sub] if sub else [root])
        for v in p.get("tx-resource", [])
        if isinstance(v, dict)
    ]
    hd = {k.lower(): v for k, v in (raw.get("req_headers") or {}).items()}
    session = get_value(root, "cache-id") or hd.get("x-cache-id")
    exp = response.get("expansion", {}) if response else {}
    targets = [
        (
            "inline"
            if "valueSet" in p
            else "canonical" if "url" in p else "implicit-or-absent"
        )
        for p in params
    ]
    forms = [
        (
            "codeableConcept"
            if "codeableConcept" in p
            else "coding" if "coding" in p else "code" if "code" in p else "none"
        )
        for p in params
    ]
    shape = [setshape(v) for v in vs]
    systems = sorted({s for item in shape for s in item[4]})
    return {
        **{
            k: d[k]
            for k in ["src", "op", "wall_ms", "req_bytes", "resp_bytes", "status"]
        },
        "valTarget": targets,
        "form": forms,
        "hasSession": bool(session),
        "onlyXSystemId": not session
        and any("x-system-cache-id" in p for p in [root, *sub]),
        "hasLegacyXSystemId": any("x-system-cache-id" in p for p in [root, *sub]),
        "uploads": [v["resourceType"] for v in tx],
        "multiCodings": multi,
        "codingCounts": [len(c.get("coding", [])) for c in cc],
        "shapes": [s[0] for s in shape],
        "hasInlineCanonical": any(v.get("url") for v in vs),
        "filterPairs": sorted(
            {
                (c.get("system", "?"), flt.get("property", "?"), flt.get("op", "?"))
                for v in vs
                for group in ("include", "exclude")
                for c in (v.get("compose") or {}).get(group, [])
                for flt in c.get("filter", [])
            }
        ),
        "explicitForm": str(get_value(root, "excludeNested", False)).lower() == "true",
        "requestedProperties": bool(root.get("property")),
        "hasConcreteLang": "displayLanguage" in root,
        "hasDefaultLang": "defaultDisplayLanguage" in root,
        "listedCodes": [s[1] for s in shape if s[1]],
        "imports": sum(s[2] for s in shape),
        "excludes": sum(s[3] for s in shape),
        "systems": systems,
        "batch": len(sub),
        "requestedCount": get_value(root, "count"),
        "offset": get_value(root, "offset"),
        "filterText": bool(get_value(root, "filter")),
        "infer": sum(
            str(get_value(p, "inferSystem", "")).lower() == "true" for p in params
        ),
        "rows": (
            flatnum(exp.get("contains", []))
            if "contains" in exp or d["op"] == "ValueSet/$expand" and "total" in exp
            else None
        ),
        "total": exp.get("total"),
        "includeDesignations": str(
            get_value(root, "includeDesignations", False)
        ).lower()
        == "true",
        "includeDefinition": str(get_value(root, "includeDefinition", False)).lower()
        == "true",
        "displayLanguages": sorted(
            {
                str(get_value(p, k))
                for p in params
                for k in ("displayLanguage", "defaultDisplayLanguage")
                if get_value(p, k)
            }
        ),
        "n_provided_vsets": len(vs),
        "fullPage": bool(
            exp
            and get_value(root, "count") is not None
            and flatnum(exp.get("contains", [])) == int(get_value(root, "count"))
        ),
    }


def grouped(rows):
    byop = collections.defaultdict(list)
    for r in rows:
        byop[r["op"]].append(r)
    out = {}
    for op, g in sorted(byop.items()):
        area = {
            "n": len(g),
            "wallMs": qstats([r["wall_ms"] for r in g]),
            "requestBytes": qstats([r["req_bytes"] for r in g]),
            "responseBytes": qstats([r["resp_bytes"] for r in g]),
            "status": dict(C(r["status"] for r in g)),
            "actualSession": sum(r["hasSession"] for r in g),
            "onlyLegacyXSystemId": sum(r["onlyXSystemId"] for r in g),
            "uploadCalls": sum(bool(r["uploads"]) for r in g),
            "uploadedResources": dict(C(t for r in g for t in r["uploads"])),
            "requestOver64KiB": sum(r["req_bytes"] >= 65536 for r in g),
            "responseOver64KiB": sum(r["resp_bytes"] >= 65536 for r in g),
        }
        if op in (
            "ValueSet/$expand",
            "ValueSet/$validate-code",
            "ValueSet/$batch-validate-code",
        ):
            area.update(
                targetItems=dict(C(x for r in g for x in r["valTarget"])),
                inlineShapeItems=dict(C(x for r in g for x in r["shapes"])),
                excludeCalls=sum(r["excludes"] > 0 for r in g),
                explicitListSizes=qstats([n for r in g for n in r["listedCodes"]]),
                anyExplicitCalls=sum(bool(r["listedCodes"]) for r in g),
                anyImportCalls=sum(r["imports"] > 0 for r in g),
                anyFilterCalls=sum(any("filter" in x for x in r["shapes"]) for r in g),
                directWholeSystemCalls=sum(
                    any("whole-system" in x for x in r["shapes"]) for r in g
                ),
            )
        if "validate-code" in op:
            area.update(
                codingFormItems=dict(C(x for r in g for x in r["form"])),
                multiCodingCalls=sum(r["multiCodings"] > 0 for r in g),
                codingPerCodeableConcept=dict(
                    C(c for r in g for c in r["codingCounts"])
                ),
                inferSystemItems=sum(r["infer"] for r in g),
            )
        if op == "ValueSet/$batch-validate-code":
            area["batchWidths"] = qstats([r["batch"] for r in g])
        if op == "ValueSet/$expand":
            area.update(
                requestedCount=dict(C(r["requestedCount"] for r in g)),
                nonzeroOffset=sum(bool(int(r["offset"] or 0)) for r in g),
                textFilter=sum(r["filterText"] for r in g),
                returned=qstats([r["rows"] for r in g if r["rows"] is not None]),
                returnedThousand=sum(r["rows"] == 1000 for r in g),
                fullPage=sum(r["fullPage"] for r in g),
                includeDefinition=sum(r["includeDefinition"] for r in g),
                includeDesignations=sum(r["includeDesignations"] for r in g),
                hasConcreteDisplayLanguage=sum(r["hasConcreteLang"] for r in g),
                defaultDisplayLanguage=sum(r["hasDefaultLang"] for r in g),
                languageValues=dict(
                    C(lang for r in g for lang in r["displayLanguages"])
                ),
                directNativeWithSimpleProjection=sum(
                    r["explicitForm"]
                    and not r["includeDesignations"]
                    and not r["requestedProperties"]
                    and len(r["systems"]) == 1
                    and r["systems"][0]
                    in (
                        "http://snomed.info/sct",
                        "http://loinc.org",
                        "http://www.nlm.nih.gov/research/umls/rxnorm",
                    )
                    for r in g
                ),
                countLargeByDirectSystem=dict(
                    C(s for r in g if (r["rows"] or 0) >= 100 for s in r["systems"])
                ),
                countLargeByFlags=dict(
                    C(
                        (
                            str(r["explicitForm"])
                            + "/"
                            + str(r["includeDesignations"])
                            + "/"
                            + str(r["requestedProperties"])
                        )
                        for r in g
                        if (r["rows"] or 0) >= 100
                    )
                ),
                excludeNested=sum(r["explicitForm"] for r in g),
                propertyRequested=sum(r["requestedProperties"] for r in g),
                inlineWithCanonical=sum(r["hasInlineCanonical"] for r in g),
                elapsedByInlineShape={
                    shape: qstats([r["wall_ms"] for r in g if shape in r["shapes"]])
                    for shape in {x for r in g for x in r["shapes"]}
                },
                elapsedByResponseRows={
                    shape: qstats([r["wall_ms"] for r in g if r["rows"] in ran])
                    for shape, ran in (
                        ("outcome", {None}),
                        ("0-9", range(0, 10)),
                        ("10-99", range(10, 100)),
                        ("100-999", range(100, 1000)),
                        ("1000+", range(1000, 1000000)),
                    )
                },
                filterLabels=dict(C(" ".join(t) for r in g for t in r["filterPairs"])),
                directSystems=dict(
                    C(s for r in g for s in r["systems"]).most_common(6)
                ),
            )
        out[op] = area
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("runs", type=Path)
    ap.add_argument("calls", type=Path)
    ap.add_argument("output", type=Path)
    opt = ap.parse_args()
    out = {}
    for split in ["development", "evaluation"]:
        for rel in ["r4", "r5"]:
            label = split + "/" + rel
            home = opt.runs / f"ig-base-{split}"
            base = results(home, rel)
            cut, tail = tails(base)
            bset = {k.rsplit("#", 1)[0] for k in base}
            source = {}
            for bid in bset:
                for r in lines(opt.calls / (bid.replace("/", "_") + ".ndjson.gz")):
                    key = f"{r['bid']}#{r['seq']}"
                    if key in base:
                        source[key] = r
            assert source.keys() == base.keys()
            responses = {
                r["n"]: r["body"]
                for r in lines(home / rel / "candidate/responses.ndjson.gz")
            }
            f = {
                k: decorate(v, source[k], responses.get(v["n"]))
                for k, v in base.items()
            }
            o = {
                "executed": len(base),
                "cutoff": cut,
                "tailN": len(tail),
                "tail": grouped([f[k] for k in tail]),
                "all": grouped(list(f.values())),
                "recurrence": {},
                "elapsedMsSum": round(sum(r["wall_ms"] for r in f.values()), 3),
                "tailElapsedMsSum": round(sum(f[k]["wall_ms"] for k in tail), 3),
            }
            all_in = set(tail)
            for arm in ["base-reverse", "candidate", "candidate-reverse"]:
                path = opt.runs / f"ig-{arm}-{split}" / rel / "candidate/results.ndjson"
                if not path.is_file():
                    continue
                check = results(opt.runs / f"ig-{arm}-{split}", rel)
                if check.keys() != base.keys():
                    continue
                cut2, tail2 = tails(check)
                inboth = tail & tail2
                all_in &= tail2
                o["recurrence"][arm] = {
                    "cutoff": cut2,
                    "tailN": len(tail2),
                    "shared": len(inboth),
                    "sharedOps": dict(C(f[k]["op"] for k in inboth)),
                    "sharedShapeByOperation": {
                        op: dict(
                            C(
                                x
                                for k in inboth
                                if f[k]["op"] == op
                                for x in f[k]["shapes"]
                            )
                        )
                        for op in ("ValueSet/$expand", "ValueSet/$validate-code")
                    },
                }
            o["inAllAvailablePasses"] = {
                "n": len(all_in),
                "ops": dict(C(f[k]["op"] for k in all_in)),
            }
            o["tailByBuild"] = dict(C(k.rsplit("#", 1)[0] for k in tail))
            o["slowest"] = [
                {
                    k: v[k]
                    for k in (
                        "src",
                        "op",
                        "wall_ms",
                        "req_bytes",
                        "resp_bytes",
                        "requestedCount",
                        "rows",
                        "total",
                        "shapes",
                        "listedCodes",
                        "uploads",
                        "batch",
                        "hasSession",
                    )
                }
                for v in sorted((f[k] for k in tail), key=lambda x: -x["wall_ms"])[:8]
            ]
            out[label] = o
    opt.output.write_text(
        json.dumps(json.loads(json.dumps(out)), sort_keys=True, indent=1) + "\n"
    )


if __name__ == "__main__":
    main()
