#!/usr/bin/env python3
"""Label each sampled EX04 request by how common its filter word is.

For a ValueSet expanded by URL with a text filter, the size of the list and
the size of the answer do not say how much text there is to search.  This asks
one server (Rust) which code systems the ValueSet lists, and how many concepts
of each whole code system match the word, and writes OUT/kind_extra.json:
sample id -> a phrase query_cost_report.py appends to the kind.

A server that does not state a total (Rust above 10,000) is recorded as
"≥10k".  Run it against a server that is not being measured.
"""
import argparse
import json
import urllib.parse
import urllib.request
from pathlib import Path


def get(url, body=None):
    request = urllib.request.Request(url, data=body and json.dumps(body).encode(),
                                     headers={"Accept": "application/fhir+json", "Content-Type": "application/fhir+json"})
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return json.load(response)
    except Exception as error:      # an answer we cannot use is "not measured"
        return {"error": str(error)}


def bucket(n):
    return "0" if n == 0 else "<100" if n < 100 else "<1k" if n < 1000 else "<10k" if n < 10_000 else "≥10k"


NAMES = {"http://snomed.info/sct": "SNOMED", "http://loinc.org": "LOINC",
         "http://www.nlm.nih.gov/research/umls/rxnorm": "RxNorm"}


def label(systems, counts):
    """E.g. "list of LOINC codes; word matches ≥10k concepts of that whole code system"."""
    if not counts or any(c is None for c in counts):
        return "word commonness not measured"
    names = "+".join(NAMES.get(s, "other") for s in systems)
    return f"list of {names} codes; word matches {bucket(max(counts))} concepts of that whole code system"


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--out", required=True)
    p.add_argument("--base", required=True)
    args = p.parse_args()
    out = Path(args.out)
    sample = [json.loads(line) for line in (out / "sample.jsonl").read_text().splitlines()]
    sample = [s for s in sample if s["case"] == "EX04" and s["entry"].get("filter")]
    systems, matches, extra, detail = {}, {}, {}, {}
    for s in sample:
        url, word = s["entry"]["url"], s["entry"]["filter"]
        if url not in systems:
            bundle = get(f"{args.base}/ValueSet?url={urllib.parse.quote(url, safe='')}")
            entries = bundle.get("entry") or [{}]
            includes = entries[0].get("resource", {}).get("compose", {}).get("include", [])
            systems[url] = sorted({i["system"] for i in includes if i.get("system")})
        counts = []
        for system in systems[url]:
            if (system, word) not in matches:
                answer = get(f"{args.base}/ValueSet/$expand", {"resourceType": "Parameters", "parameter": [
                    {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active",
                                                      "compose": {"include": [{"system": system}]}}},
                    {"name": "filter", "valueString": word}, {"name": "count", "valueInteger": 1}]})
                expansion = answer.get("expansion")
                if expansion is None:
                    matches[(system, word)] = None
                elif expansion.get("total") is not None:
                    matches[(system, word)] = expansion["total"]
                else:
                    matches[(system, word)] = 10_000 if expansion.get("contains") else 0
            counts.append(matches[(system, word)])
        detail[s["id"]] = {"systems": systems[url], "matches": counts}
        extra[s["id"]] = label(systems[url], counts)
    (out / "kind_extra.json").write_text(json.dumps(extra, indent=0, ensure_ascii=False))
    (out / "kind_extra.detail.json").write_text(json.dumps(detail, ensure_ascii=False))
    from collections import Counter
    for label, n in Counter(extra.values()).most_common():
        print(n, label)


if __name__ == "__main__":
    main()
