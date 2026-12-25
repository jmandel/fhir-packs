#!/usr/bin/env python3
"""tab179.py TAG [BASE ...] -- per-request per-call minimum (ms) of rs0 and js for a runA tag (148: runs/TAG-148-*/
calls.ndjson; 149: results/TAG/149-*.ndjson). Prints: counts vs JS, median rs/js, totals, the requests slower than JS
by >10% and >= 1 ms, and for each BASE tag the requests slower than BASE's rs0 by >10% and >= 1 ms."""
import json, glob, sys, collections, os, statistics
T = os.path.expanduser('~/hobby/.agent-scratch/fhirsmith-next/task163')

def load(tag):
    rows = {}
    for f in glob.glob(f'{T}/runs/{tag}-148-*/calls.ndjson'):
        m = collections.defaultdict(lambda: collections.defaultdict(list)); st = collections.defaultdict(dict)
        for l in open(f):
            c = json.loads(l)
            if c['ms'] is None: continue
            m[c['id']][c['target']].append(c['ms'])
            if c['round'] == 1: st[c['id']][c['target']] = c['st'] if not c['err'] else c['err']
        for i, d in m.items(): rows['148/' + i] = {k: (min(v), st[i].get(k)) for k, v in d.items()}
    for f in glob.glob(f'{T}/results/{tag}/149-*.ndjson'):
        for l in open(f):
            R = json.loads(l)
            rows['149/' + R['label']] = {k: (R[k]['min'], R[k].get('status')) for k in ('rs0', 'js') if k in R and R[k].get('ms')}
    return rows

tag = sys.argv[1]; rows = load(tag)
full = {i: d for i, d in rows.items() if 'rs0' in d and 'js' in d}
print(f'{tag}: {len(rows)} requests, {len(full)} with both')
faster = sum(d['rs0'][0] < d['js'][0] for d in full.values())
ratios = [d['rs0'][0] / max(d['js'][0], 1e-3) for d in full.values()]
print(f'faster than JS: {faster}; median rs/js {statistics.median(ratios):.3f}; '
      f'total rs {sum(d["rs0"][0] for d in full.values())/1000:.1f} s, js {sum(d["js"][0] for d in full.values())/1000:.1f} s')
slow = sorted(((d['rs0'][0] / d['js'][0], i, d) for i, d in full.items()
               if d['rs0'][0] > 1.1 * d['js'][0] and d['rs0'][0] >= 1), reverse=True)
print(f'slower than JS by >10% and >=1 ms: {len(slow)}')
for r, i, d in slow:
    print(f"  {i:52} rs {d['rs0'][0]:9.1f} js {d['js'][0]:9.1f} x{r:6.2f}  st {d['rs0'][1]}/{d['js'][1]}")
for base in sys.argv[2:]:
    b = load(base); worse = []
    for i, d in full.items():
        if i in b and 'rs0' in b[i]:
            o, n = b[i]['rs0'][0], d['rs0'][0]
            if n > 1.1 * o and n - o >= 1: worse.append((n - o, i, o, n, d['js'][0]))
    better = sum(1 for i, d in full.items() if i in b and 'rs0' in b[i] and d['rs0'][0] < 0.9 * b[i]['rs0'][0] and b[i]['rs0'][0] - d['rs0'][0] >= 1)
    print(f'vs {base}: {len(worse)} slower by >10% and >=1 ms, {better} faster by >10% and >=1 ms; '
          f'total {base} {sum(b[i]["rs0"][0] for i in full if i in b and "rs0" in b[i])/1000:.1f} s')
    for dlt, i, o, n, j in sorted(worse, reverse=True):
        print(f'  {i:52} {base} {o:8.1f} -> {n:8.1f} (js {j:.1f})')
