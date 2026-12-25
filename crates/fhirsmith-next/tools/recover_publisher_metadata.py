"""Restore metadata omitted by the corpus extractor from the original qa-tx HTML."""
import argparse
import gzip
import hashlib
import html
import json
from pathlib import Path
import re
from urllib.parse import urlsplit

ENTRY = re.compile(r'^<hr/><a name="l(\d+)"> </a>')
PRE = re.compile(r'<pre>\n?(.*?)</pre>', re.DOTALL)


def metadata_records(path, wanted):
    """Retain HTML only for selected entries. Publisher sequence numbers are per build."""
    if not path.is_file() or not wanted:
        return
    with gzip.open(path, 'rt', encoding='utf-8', errors='replace') as src:
        active = None
        lines = []
        for line in src:
            if match := ENTRY.match(line):
                if active in wanted:
                    yield active, ''.join(lines)
                active = int(match[1])
                lines = []
            elif active in wanted:
                lines.append(line)
        if active in wanted:
            yield active, ''.join(lines)


def verified_body(record, chunk):
    blocks = PRE.findall(chunk)
    if len(blocks) < 2:
        return None
    request = html.unescape(blocks[0]).lstrip('\n').partition('\n')[0].split()
    response = html.unescape(blocks[1]).lstrip('\n')
    head, sep, raw = response.partition('\n\n')
    if (not sep or request[:2] != [record['method'], record['url']]
            or head.partition('\n')[0].strip() != str(record['status'])
            or hashlib.sha1(raw.encode()).hexdigest()[:16] != record['resp_sha']
            or len(raw.strip()) != record['resp_len']):
        raise ValueError(f"Transcript identity mismatch for {record['bid']}#{record['seq']}")
    try:
        value = json.loads(raw)
    except json.JSONDecodeError:
        return None
    return value if isinstance(value, dict) and value.get('resourceType') else None


def recover(transcripts, builds, archive, destination, release="r4"):
    destination.mkdir()
    restored = {}
    for build in builds.read_text().splitlines():
        if not build.strip():
            continue
        name = build.strip().replace('/', '_')
        source = transcripts / (name + '.ndjson.gz')
        wanted = {}
        line_number = {}
        with gzip.open(source, 'rt', encoding='utf-8') as src:
            for index, line in enumerate(src):
                row = json.loads(line)
                if (row.get('resp_body') is None and row.get('resp_sha')
                        and urlsplit(row['url']).path == f"/{release}/metadata"):
                    wanted[row['seq']] = row
                    line_number[row['seq']] = index
        updates = {}
        for seq, chunk in metadata_records(archive / (name + '.html.gz'), wanted):
            row = wanted[seq]
            value = verified_body(row, chunk)
            if value is not None:
                updates[line_number[seq]] = {**row, 'resp_body': value}
                restored[f"{row['bid']}#{seq}"] = row['resp_sha']
        with gzip.open(source, 'rt', encoding='utf-8') as src, gzip.open(
                destination / source.name, 'wt', encoding='utf-8') as dest:
            for index, line in enumerate(src):
                if index in updates:
                    line = json.dumps(updates[index], separators=(',', ':')) + '\n'
                dest.write(line)
    (destination / 'restored.json').write_text(json.dumps(restored, indent=2, sort_keys=True)+'\n')
    print(f"Recovered {len(restored)} original {release.upper()} metadata responses")


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ('transcripts', 'builds', 'archive', 'destination'):
        parser.add_argument(key, type=Path)
    parser.add_argument("--release", choices=("r4", "r5"), default="r4")
    args = parser.parse_args()
    recover(args.transcripts, args.builds, args.archive, args.destination, args.release)
