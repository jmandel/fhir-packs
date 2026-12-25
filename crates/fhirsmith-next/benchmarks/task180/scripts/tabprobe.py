#!/usr/bin/env python3
"""tabprobe.py FILE:SRV[=LABEL] ... -- per request: after 1.5 s idle, after 10 s idle (ms, page faults), back to back (min ms)"""
import json, sys, collections
cols = []; data = collections.defaultdict(dict)
for a in sys.argv[1:]:
    f, rest = a.split(':'); srv, _, lab = rest.partition('='); lab = lab or f'{f}/{srv}'; cols.append(lab)
    for l in open(f'results/{f}.ndjson'):
        r = json.loads(l)
        if r['srv'] != srv: continue
        c = r['cold']; w = min(r['warm'], key=lambda x: x['ms'])
        cell = ' / '.join(f"{c[k]['ms']:.1f} ({c[k]['flt']:,})" for k in c) + f" / {w['ms']:.1f}"
        data[r['id']].setdefault(lab, []).append(cell)
print('| request | ' + ' | '.join(cols) + ' |'); print('|---' * (len(cols) + 1) + '|')
for i, d in data.items(): print(f'| `{i}` | ' + ' | '.join('<br>'.join(d.get(c, ['-'])) for c in cols) + ' |')
