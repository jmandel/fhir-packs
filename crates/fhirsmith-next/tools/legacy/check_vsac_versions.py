#!/usr/bin/env python3
"""Check current and historical CommonLOINCLabCodes on the LOINC 2.82 regression profile."""

import argparse
import json
from urllib.parse import urlencode
from urllib.request import urlopen

URL = "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1267.17"
SYSTEM = "http://loinc.org"
# Distinct authored codes in the versioned NLM lists, checked on LOINC 2.82.
TOTALS = {"20241009": 18566, "20260403": 18562}
MEMBERS = {
    "20241009": {"32788-2": True, "1-8": False, "12-5": False},
    "20260403": {"32788-2": False, "1-8": True, "12-5": True},
}


def check(base, latest):
    def get(operation, parameters):
        url = (
            base.rstrip("/")
            + "/ValueSet/"
            + operation
            + "?"
            + urlencode({"url": URL, **parameters})
        )
        with urlopen(url, timeout=60) as response:
            return json.load(response)

    counts = {}
    results = []
    for version in dict.fromkeys([*MEMBERS, latest, None]):
        selected = version or latest
        parameters = {"valueSetVersion": version} if version else {}
        page = get("$expand", {**parameters, "count": 0})
        total = page.get("expansion", {}).get("total")
        if (
            page.get("version") != selected
            or page.get("url") != URL
            or type(total) != int
            or total <= 0
        ):
            raise ValueError(
                f"{version or 'current'} selected {page.get('version')} with total {total}"
            )
        if selected in TOTALS and total != TOTALS[selected]:
            raise ValueError(f"{selected}: expected {TOTALS[selected]} LOINC entries, got {total}")
        if version is None and counts[latest] != total:
            raise ValueError(
                "Current expansion and its explicit version have different totals"
            )
        counts[selected] = total
        decisions = {}
        for code, expected in MEMBERS.get(selected, {}).items():
            body = get("$validate-code", {**parameters, "system": SYSTEM, "code": code})
            decisions[code] = next(
                (
                    p.get("valueBoolean")
                    for p in body.get("parameter", [])
                    if p.get("name") == "result"
                ),
                None,
            )
            if decisions[code] is not expected:
                raise ValueError(
                    f"{version or 'current'} {code}: expected {expected}, got {decisions[code]}"
                )
        results.append(
            {
                "requested": version,
                "selected": selected,
                "total": total,
                "membership": decisions,
            }
        )
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--base-url",
        required=True,
        help="FHIR endpoint with the VSAC snapshot and LOINC installed",
    )
    parser.add_argument(
        "--latest", default="20260403", help="expected current NLM business version"
    )
    args = parser.parse_args()
    print(json.dumps(check(args.base_url, args.latest), indent=2))
