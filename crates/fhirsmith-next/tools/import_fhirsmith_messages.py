#!/usr/bin/env python3
"""Extract FHIRsmith's message bundles for the message ids this server reports.

usage: import_fhirsmith_messages.py TRANSLATIONS_DIR SRC_DIR OUT.json

TRANSLATIONS_DIR is FHIRsmith's `translations/` (Messages.properties and Messages_<lang>.properties,
read as library/i18nsupport.js reads them: the language from the file name, `_` -> `-`). The
ids kept are those named as a string literal somewhere under SRC_DIR (the Rust sources), with or
without a `_one`/`_other` plural suffix. Empty values are left out (i18nsupport.js treats them as
missing). Output: {"<id>": {"<lang>": "<template>", ...}, ...}, sorted, UTF-8.
"""
import json
import re
import sys
from pathlib import Path


def parse_properties(text):
    """Java .properties as the `properties-file` package reads it: comments (# !), key and
    value split at the first unescaped = : or whitespace, backslash escapes, line continuation."""
    out = {}
    lines = text.replace('\r\n', '\n').replace('\r', '\n').split('\n')
    i = 0
    while i < len(lines):
        line = lines[i].lstrip(' \t\f')
        i += 1
        if not line or line[0] in '#!':
            continue
        # join continuation lines (an odd number of trailing backslashes)
        while (len(line) - len(line.rstrip('\\'))) % 2 == 1 and i < len(lines):
            line = line[:-1] + lines[i].lstrip(' \t\f')
            i += 1
        key, j = [], 0
        while j < len(line):
            c = line[j]
            if c == '\\' and j + 1 < len(line):
                key.append(line[j:j + 2]); j += 2; continue
            if c in '=: \t\f':
                break
            key.append(c); j += 1
        while j < len(line) and line[j] in ' \t\f':
            j += 1
        if j < len(line) and line[j] in '=:':
            j += 1
            while j < len(line) and line[j] in ' \t\f':
                j += 1
        out[unescape(''.join(key))] = unescape(line[j:])
    return out


def unescape(s):
    def rep(m):
        e = m.group(1)
        if e.startswith('u'):
            return chr(int(e[1:], 16))
        return {'t': '\t', 'n': '\n', 'r': '\r', 'f': '\f'}.get(e, e)
    return re.sub(r'\\(u[0-9a-fA-F]{4}|.)', rep, s)


def main():
    tdir, src, out = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
    bundles = {'en': parse_properties((tdir / 'Messages.properties').read_text(encoding='utf-8'))}
    for f in sorted(tdir.glob('Messages_*.properties')):
        bundles[f.name[len('Messages_'):-len('.properties')].replace('_', '-')] = parse_properties(f.read_text(encoding='utf-8'))
    literals = set()
    for f in sorted(src.rglob('*.rs')):
        literals.update(re.findall(r'"([A-Za-z][A-Za-z0-9_]+)"', f.read_text(encoding='utf-8')))
    ids = sorted(k for k in bundles['en'] if k in literals or re.sub(r'_(one|other)$', '', k) in literals)
    result = {}
    for k in ids:
        result[k] = {lang: b[k] for lang, b in sorted(bundles.items()) if b.get(k)}
    out.write_text(json.dumps(result, ensure_ascii=False, indent=0, sort_keys=True) + '\n', encoding='utf-8')
    print(f'{len(ids)} ids, {sum(len(v) for v in result.values())} templates', file=sys.stderr)


if __name__ == '__main__':
    main()
