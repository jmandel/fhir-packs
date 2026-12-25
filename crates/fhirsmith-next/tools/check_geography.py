#!/usr/bin/env python3
"""Compare geography operations with the pinned FHIRsmith provider oracle."""

import argparse
import json
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from check_procedural import lookup_projection, parameters, part, values


def check(base, oracle, clinical):
    calls = {}

    def call(label, route, fields, status=200):
        body = parameters(fields)
        request = Request(
            f"{base}/{route}",
            json.dumps(body).encode(),
            {"Content-Type": "application/fhir+json"},
        )
        try:
            response = urlopen(request, timeout=30)
        except HTTPError as error:
            response = error
        with response:
            result = json.load(response)
            assert response.status == status, (label, response.status, result)
            calls[label] = {"request": body, "response": result}
            return result

    def value_set(system, key=None, operator=None, operand=None):
        include = {"system": system}
        if key:
            include["filter"] = [{"property": key, "op": operator, "value": operand}]
        return part(
            "valueSet",
            "resource",
            {"resourceType": "ValueSet", "compose": {"include": [include]}},
        )

    def expand(label, include, expected, **options):
        fields = [include, part("excludeNested", "valueBoolean", True)]
        fields.extend(
            part(
                name,
                "valueBoolean" if isinstance(value, bool) else "valueInteger",
                value,
            )
            for name, value in options.items()
        )
        response = call(label, "ValueSet/$expand", fields)["expansion"]
        offset = options.get("offset", 0)
        count = options.get("count", len(expected))
        actual = response.get("contains", [])
        assert response["total"] == len(expected), (label, response["total"])
        assert [
            (row["code"], row["display"], row.get("inactive", False)) for row in actual
        ] == [
            (row["code"], row["display"], row["inactive"])
            for row in expected[offset : offset + count]
        ], label

    countries = oracle["iso"]
    areas = oracle["areas"]
    iso, area = countries["system"], areas["system"]
    expand("ISO inventory", value_set(iso), countries["rows"])
    expand("M49 inventory", value_set(area), areas["rows"])
    expand(
        "ISO anchored alternation",
        value_set(iso, "code", "regex", "US|NZ"),
        oracle["anchored"],
    )
    alpha2 = value_set(iso, "code", "regex", "[A-Z]{2}")
    expand("ISO alpha-2", alpha2, oracle["alpha2"])
    expand(
        "ISO active alpha-2",
        alpha2,
        [row for row in oracle["alpha2"] if not row["inactive"]],
        activeOnly=True,
    )
    region = value_set(area, "type", "=", "region")
    expand("M49 type alias", region, oracle["regions"])
    expand(
        "M49 class region", value_set(area, "class", "=", "region"), oracle["regions"]
    )
    country = value_set(area, "class", "=", "country")
    expand("M49 country page", country, oracle["countries"], offset=203, count=7)
    expand("M49 country count", country, oracle["countries"], count=0)
    expand("M49 exact case", value_set(area, "type", "=", "Region"), [])

    def validates(label, vs, system, code, expected):
        body = call(
            label,
            "ValueSet/$validate-code",
            [vs, part("system", "valueUri", system), part("code", "valueCode", code)],
        )
        assert values(body, "result", "valueBoolean") == [expected], (label, body)

    validates("M49 region member through alias", region, area, "001", True)
    validates("M49 rejects country in region", region, area, "004", False)
    validates("M49 preserves code zeros", country, area, "4", False)
    validates("ISO regex rejects alpha-3", alpha2, iso, "USA", False)
    validates("ISO code case", alpha2, iso, "nz", False)

    def lookup(label, system, code, extra=()):
        return call(
            label,
            "CodeSystem/$lookup",
            [
                part("system", "valueUri", system),
                part("code", "valueCode", code),
                *extra,
            ],
        )

    fr = oracle["french"]
    french = lookup(
        "French country display",
        iso,
        fr["code"],
        [part("displayLanguage", "valueCode", "fr")],
    )
    assert values(french, "display", "valueString") == [fr["display"]]
    assert values(french, "version", "valueString") == [countries["version"]]
    obsolete = next(r for r in countries["rows"] if r["inactive"])
    inactive = lookup(
        "Former ISO code",
        iso,
        obsolete["code"],
        [part("property", "valueCode", "definition")],
    )
    assert values(inactive, "display", "valueString") == [obsolete["display"]]
    assert values(inactive, "definition", "valueString") == [obsolete["definition"]]
    cases = [
        (oracle["regions"][0], "region"),
        (oracle["countries"][0], "country"),
    ]
    for row, category in cases:
        fact = lookup(
            f"M49 {category} lookup",
            area,
            row["code"],
            [part("property", "valueCode", "class")],
        )
        assert values(fact, "display", "valueString") == [row["display"]]
        assert values(fact, "version", "valueString") == []
        assert lookup_projection(fact)["class"]["valueCode"] == category

    if clinical:
        legacy = lookup(
            "Explicit older ISO provider",
            iso,
            "TW",
            [part("version", "valueString", "20210120")],
        )
        assert values(legacy, "version", "valueString") == ["20210120"]
        assert values(legacy, "display", "valueString") == [
            "Taiwan (Province of China)"
        ]
    return calls


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", help="FHIR R4 or R5 base URL")
    parser.add_argument("oracle", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--clinical", action="store_true")
    args = parser.parse_args()
    controls = check(
        args.base.rstrip("/"), json.loads(args.oracle.read_text()), args.clinical
    )
    args.output.write_text(json.dumps(controls, ensure_ascii=False, indent=2) + "\n")
    print(f"{len(controls)} geography checks passed on {args.base}")


if __name__ == "__main__":
    main()
