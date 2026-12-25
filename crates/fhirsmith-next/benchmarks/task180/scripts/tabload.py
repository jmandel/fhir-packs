#!/usr/bin/env python3
"""tabload.py -- task 180's load runs: scale cells (task171/runs/t180-scale-*), HS cells (task171/hs/results/t180-hs-*),
memory of each scope (idle at start, peak, at the end, after 70 s idle) and the upload plateau logs (logs/mm-*.log).
Prints markdown-ish rows; writes JSON to argv[1] if given."""
import json, os, sys, glob, re
H = os.path.expanduser('~/hobby/.agent-scratch/fhirsmith-next'); T = f'{H}/task171'; K = f'{H}/task180'
out = {'scale': {}, 'hs': {}, 'mem': {}, 'mm': {}}
def cgmem(R):
    r = {}
    for k in ('idle', 'end', 'idle70'):
        f = f'{R}/cg-{k}.json'
        if os.path.exists(f): j = json.load(open(f)); r[k] = j['mem']; r['peak'] = j['peak']; r['oom'] = j['oom_kill']
    return r
for R in sorted(glob.glob(f'{T}/runs/t180-scale-*')):
    tag = os.path.basename(R)[len('t180-scale-'):]
    for d in sorted(glob.glob(f'{R}/*-c*')):
        mix, c = os.path.basename(d).rsplit('-c', 1)
        try: s = json.load(open(f'{d}/summary.json'))['groups'][mix]; g = json.load(open(f'{d}/cg.json'))
        except Exception: continue
        out['scale'][f'{tag}/{mix}/{c}'] = {'rps': s['ok_rps'], 'p50': s['ms_200']['p50'], 'p99': s['ms_200']['p99'],
            'non200': sum(v for k, v in s['status'].items() if k != '200'),
            'cores': round((g['after']['cpu_s'] - g['before']['cpu_s']) / g['wall_s'], 2), 'mem': g['after']['mem']}
    out['mem'][f'scale/{tag}'] = cgmem(R)
for R in sorted(glob.glob(f'{T}/runs/t180-hs-*')):
    tag = os.path.basename(R)[len('t180-hs-'):]
    for f in sorted(glob.glob(f'{T}/hs/results/t180-hs-{tag}/rs/benchmark/*_vus*.json')):
        t, v = os.path.basename(f)[:-5].split('_vus'); d = json.load(open(f))
        g = json.load(open(f'{R}/cg/{t}_vus{v}.json'))
        out['hs'][f'{tag}/{t}/{v}'] = {'rps': d['throughput'], 'p50': d['duration']['p50'], 'p95': d['duration']['p95'],
            'err': d['error_rate'], 'cores': round((g['after']['cpu_s'] - g['before']['cpu_s']) / g['wall_s'], 2),
            'mem': g['after']['mem'], 'peak': g['after']['peak']}
    out['mem'][f'hs/{tag}'] = cgmem(R)
for f in sorted(glob.glob(f'{K}/logs/mm-*.log')):
    out['mm'][os.path.basename(f)[3:-4]] = [l.strip() for l in open(f) if re.search(r'after|highest| 15 |start', l)]
for k, v in out['scale'].items(): print('scale', k, v)
for k, v in out['hs'].items(): print('hs', k, v)
for k, v in out['mem'].items(): print('mem', k, v)
for k, v in out['mm'].items(): print('mm', k, *v, sep='\n  ')
if len(sys.argv) > 1: json.dump(out, open(sys.argv[1], 'w'), indent=1)
