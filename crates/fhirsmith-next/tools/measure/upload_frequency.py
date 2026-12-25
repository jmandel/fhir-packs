"""Count repeated large tx-resource values within recorded IG builds.

The transcript stores parsed JSON. Compact encoding preserves field order but
cannot reconstruct the sender's whitespace, escapes or exact wire size.
"""
import argparse
import gzip
import hashlib
import json
from collections import Counter
from pathlib import Path

MIN_BYTES = 32 * 1024


def count_build(lines):
    counts = Counter(builds=1)
    seen = set()
    for line in lines:
        call = json.loads(line)
        counts["calls"] += 1
        if call["req_len"] < MIN_BYTES:
            continue
        counts["large_requests"] += 1
        body = call["req_body"]
        if call["req_truncated"] or not isinstance(body, dict):
            counts["unusable"] += 1
            continue
        params = body.get("parameter", [])
        session = call["req_headers"].get("x-cache-id") or any(
            p.get("name") == "cache-id" for p in params)
        if not session:
            counts["large_requests_without_id"] += 1
        for p in params:
            resource = p.get("resource")
            if p.get("name") != "tx-resource" or not isinstance(resource, dict):
                continue
            data = json.dumps(resource, separators=(",", ":"), ensure_ascii=False).encode()
            if len(data) < MIN_BYTES:
                continue
            if session:
                counts["resources_with_id"] += 1
                continue
            counts["resources_without_id"] += 1
            digest = hashlib.sha256(data).digest()
            if digest in seen:
                counts["repeated_without_id"] += 1
            seen.add(digest)
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="IG corpus calls directory")
    args = parser.parse_args()
    total = Counter()
    largest = 0
    for path in args.directory.glob("*.ndjson.gz"):
        with gzip.open(path) as lines:
            counts = count_build(lines)
        total.update(counts)
        repeats = counts["repeated_without_id"]
        total["builds_with_repeats"] += int(repeats > 0)
        largest = max(largest, repeats)
    if not total["builds"]:
        parser.error("no *.ndjson.gz files found")
    print(json.dumps(dict(total, max_repeats_per_build=largest), indent=2))


if __name__ == "__main__":
    main()
