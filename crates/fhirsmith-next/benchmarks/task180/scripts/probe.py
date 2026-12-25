#!/usr/bin/env python3
"""probe.py OUT.ndjson [IDS] -- inside trio.sh, against each server in SRVS: for each selected request
(task180 req148-sel.json, req149-sel.ndjson): one warm-up send, then for each pause in IDLES (default "1.5,10") an
idle wait and a timed send, then WARM timed sends back to back. For each timed send: wall ms, minor page faults
and CPU ms of the server (all threads), and per thread (name:tid) the faults and CPU ms where either is non-zero.
Body sha256 recorded (answers compared across binaries/options by cmp.py, ids/timestamps masked)."""
import json, sys, os, time, http.client, hashlib, re
K = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRV = {kv.split('=')[0]: tuple(map(int, kv.split('=')[1].split(':'))) for kv in os.environ['SRVS'].split()}
IDLES = [float(x) for x in os.environ.get('IDLES', '1.5,10').split(',') if x]
WARM = int(os.environ.get('WARM', '5')); REPS = int(os.environ.get('REPS', '1'))
H = {'Content-Type': 'application/fhir+json', 'Accept': 'application/fhir+json'}
reqs = []
for r in json.load(open(f'{K}/req148-sel.json')):
    reqs.append(('148/' + r['id'], r.get('method', 'POST' if r.get('body') is not None else 'GET'), '/r4/' + r['path'],
                 json.dumps(r['body']).encode() if r.get('body') is not None else None))
for l in open(f'{K}/req149-sel.ndjson'):
    q = json.loads(l)
    b = q['raw'].encode() if 'raw' in q else open(q['file'], 'rb').read() if 'file' in q else None
    reqs.append(('149/' + q['label'], q.get('method', 'POST'), q['path'], b))
only = sys.argv[2].split(',') if len(sys.argv) > 2 and sys.argv[2] else None
if only: reqs = [r for r in reqs if any(r[0].endswith(o) for o in only)]
MASK = re.compile(rb'"(id|timestamp|lastUpdated)"\s*:\s*"[^"]*"|urn:uuid:[0-9a-f-]+|127\.0\.0\.1:\d+')
def mem(pid):
    d = {}
    for l in open(f'/proc/{pid}/smaps_rollup'):
        k = l.split(':')[0]
        if k in ('Rss', 'Anonymous', 'LazyFree'): d[k] = int(l.split()[1]) >> 10
    return d
def stat(pid):
    d = {}
    for t in os.listdir(f'/proc/{pid}/task'):
        try:
            s = open(f'/proc/{pid}/task/{t}/stat').read()
            name = s[s.index('(') + 1:s.rindex(')')]
            f = s.rsplit(')', 1)[1].split()
            cpu = int(open(f'/proc/{pid}/task/{t}/schedstat').read().split()[0])
            d[f'{name}:{t}'] = (int(f[7]), cpu)
        except OSError: pass
    return d
def send(port, pid, m, p, b):
    c = http.client.HTTPConnection('127.0.0.1', port, timeout=300)
    mm = mem(pid); a = stat(pid); t = time.perf_counter()
    c.request(m, p, body=b, headers=H); r = c.getresponse(); d = r.read()
    ms = (time.perf_counter() - t) * 1000; z = stat(pid); c.close()
    th = {}
    for k, (f1, c1) in z.items():
        f0, c0 = a.get(k, (0, 0)); df, dc = f1 - f0, (c1 - c0) / 1e6
        if df or dc >= 0.05: th[k] = [df, round(dc, 2)]
    return {'ms': round(ms, 2), 'flt': sum(v[0] for v in th.values()), 'cpu': round(sum(v[1] for v in th.values()), 1),
            'st': r.status, 'len': len(d), 'sha': hashlib.sha256(MASK.sub(b'', d)).hexdigest()[:16], 'th': th, 'mem': mm}
def top(x):  # thread with most CPU
    return max(x['th'].items(), key=lambda kv: kv[1][1])[0] if x['th'] else '-'
out = open(sys.argv[1], 'a')
for rep in range(REPS):
    for name, m, p, b in reqs:
        for k, (port, pid) in SRV.items():
            w0 = send(port, pid, m, p, b)
            cold = {}
            for idle in IDLES:
                time.sleep(idle); cold[str(idle)] = send(port, pid, m, p, b)
            warm = [send(port, pid, m, p, b) for _ in range(WARM)]
            rec = {'id': name, 'srv': k, 'rep': rep, 'warmup': w0, 'cold': cold, 'warm': warm, 'conf': os.environ.get('CONF', '')}
            out.write(json.dumps(rec) + '\n'); out.flush()
            wm = min(warm, key=lambda x: x['ms'])
            cs = ' | '.join(f"{i}s {c['ms']:7.1f} ms {c['flt']:6d} flt {top(c)} lazy {c['mem'].get('LazyFree')}" for i, c in cold.items())
            print(f"{name:38} {k} warmup {top(w0)} | {cs} | b2b {wm['ms']:7.1f} ms {wm['flt']:6d} flt", flush=True)
