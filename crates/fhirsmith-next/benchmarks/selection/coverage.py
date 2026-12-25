"""Count routing eligibility from the published wire pool and the actual replayed Publisher requests."""
import argparse
import collections
import gzip
import json
from pathlib import Path
from urllib.parse import parse_qs, urlsplit


def records(path):
    opener = gzip.open if path.suffix == ".gz" else open
    with opener(path, "rt") as src:
        yield from map(json.loads, src)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("experiment", type=Path, help="tx055-integration with all-pools.ndjson and ig-base-* ledgers")
    parser.add_argument("calls", type=Path, help="original igcorpus/corpus/calls directory")
    parser.add_argument("vsac", type=Path, help="unpacked us.nlm.vsac#0.24.0/package directory")
    args = parser.parse_args()
    eligible = collections.Counter()
    for row in records(args.experiment / "all-pools.ndjson"):
        case = row["case"]
        eligible["all distinct Round 0 wires"] += 1
        if case in {"EX03", "EX07", "EX08"}:
            eligible[case] += 1
        elif case == "EX04":
            params = parse_qs(urlsplit(row["wire"]["path"]).query)
            if "filter" not in params:
                eligible["EX04 without text"] += 1
                continue
            ident = params["url"][0].rsplit("/", 1)[-1]
            vs = json.loads((args.vsac / f"ValueSet-{ident}.json").read_bytes())
            includes = vs["compose"]["include"]
            assert len(includes) == 1 and includes[0].get("concept")
            eligible["EX04 " + includes[0]["system"]] += 1
    print(dict(eligible))
    for label in ("development", "evaluation"):
        for release in ("r4", "r5"):
            ledger = args.experiment / f"ig-base-{label}" / release / "candidate/results.ndjson"
            executed = {r["src"]: r["op"] for r in records(ledger) if "wall_ms" in r}
            by_build = {src.rsplit("#", 1)[0] for src in executed}
            counts = collections.Counter()
            for bid in by_build:
                for req in records(args.calls / (bid.replace("/", "_") + ".ndjson.gz")):
                    op = executed.get(f"{req['bid']}#{req['seq']}")
                    if op != "ValueSet/$expand":
                        continue
                    body = req.get("req_body") or {}
                    if isinstance(body, str):
                        body = json.loads(body)
                    filtered = "filter" in parse_qs(urlsplit(req["url"]).query) or any(
                        p.get("name") == "filter" and p.get("valueString", "").strip()
                        for p in body.get("parameter", []))
                    counts["with text" if filtered else "without text"] += 1
            assert sum(counts.values()) == list(executed.values()).count("ValueSet/$expand")
            print(label, release, len(executed), dict(counts))


if __name__ == "__main__":
    main()
