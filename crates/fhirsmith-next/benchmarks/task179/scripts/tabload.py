#!/usr/bin/env python3
"""tabload.py -- task 179's load cells in task 171's results.json shape: scale (task171/runs/scale-SIDE-c179) and
hs (task171/hs/results/hs-SIDE-c179, cgroup task171/runs/hs-SIDE-c179/cg). Writes JSON to argv[1]."""
import json, os, sys, glob
T = os.path.expanduser('~/hobby/.agent-scratch/fhirsmith-next/task171')
out = {'scale': {}, 'hs': {}, 'mem': {}}
for side in ('rs', 'js', 'jsc'):
    R = f'{T}/runs/scale-{side}-c179'
    if os.path.isdir(R):
        for d in sorted(glob.glob(f'{R}/*-c*')):
            mix, c = os.path.basename(d).rsplit('-c', 1)
            try: s = json.load(open(f'{d}/summary.json'))['groups'][mix]; g = json.load(open(f'{d}/cg.json'))
            except Exception: continue
            out['scale'][f'{side}/{mix}/{c}'] = {'ok_rps': s['ok_rps'], 'ms': s['ms_200'], 'status': s['status'],
                'cores': round((g['after']['cpu_s'] - g['before']['cpu_s']) / g['wall_s'], 2), 'mem_mib': g['after']['mem']}
        try:
            i, e = json.load(open(f'{R}/cg-idle.json')), json.load(open(f'{R}/cg-end.json'))
            out['mem'][f'scale/{side}'] = {'idle': i['mem'], 'peak': e['peak'], 'anon_end': e['anon'], 'oom': e['oom_kill']}
        except Exception: pass
    R = f'{T}/runs/hs-{side}-c179'; B = f'{T}/hs/results/hs-{side}-c179/{side}/benchmark'
    for f in sorted(glob.glob(f'{B}/*_vus*.json')):
        t, v = os.path.basename(f)[:-5].split('_vus'); d = json.load(open(f))
        g = json.load(open(f'{R}/cg/{t}_vus{v}.json'))
        out['hs'][f'{side}/{t}/{v}'] = {'rps': d['throughput'], 'ms': d['duration'], 'error_rate': d['error_rate'],
            'checks_fail': d.get('checks_fail'), 'cores': round((g['after']['cpu_s'] - g['before']['cpu_s']) / g['wall_s'], 2)}
    try:
        i, e = json.load(open(f'{R}/cg-idle.json')), json.load(open(f'{R}/cg-end.json'))
        out['mem'][f'hs/{side}'] = {'idle': i['mem'], 'peak': e['peak'], 'anon_end': e['anon'], 'oom': e['oom_kill']}
    except Exception: pass
json.dump(out, open(sys.argv[1], 'w'), indent=1)
