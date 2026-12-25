#!/usr/bin/env python3
"""pf.py OUTDIR ID[,ID] -- inside trio.sh: per request, on rs1: two warm-up sends, then perf record of page faults
(call graph, frame-less dwarf) over N sends (IDLE s apart), report by caller."""
import json, sys, os, time, subprocess, signal
sys.argv, out, ids = sys.argv[:1], sys.argv[1], sys.argv[2].split(',')
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
os.makedirs(out, exist_ok=True)
import importlib.util
K = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
srv = {kv.split('=')[0]: tuple(map(int, kv.split('=')[1].split(':'))) for kv in os.environ['SRVS'].split()}
port, pid = srv[os.environ.get('SRV', 'rs1')]
spec = importlib.util.spec_from_file_location('probe_reqs', os.path.join(os.path.dirname(os.path.abspath(__file__)), 'probe.py'))
import http.client
H = {'Content-Type': 'application/fhir+json', 'Accept': 'application/fhir+json'}
reqs = {}
for r in json.load(open(f'{K}/req148-sel.json')):
    reqs['148/' + r['id']] = (r.get('method', 'POST' if r.get('body') is not None else 'GET'), '/r4/' + r['path'], json.dumps(r['body']).encode() if r.get('body') is not None else None)
for l in open(f'{K}/req149-sel.ndjson'):
    q = json.loads(l)
    reqs['149/' + q['label']] = (q.get('method', 'POST'), q['path'], q['raw'].encode() if 'raw' in q else open(q['file'], 'rb').read() if 'file' in q else None)
def send(m, p, b):
    c = http.client.HTTPConnection('127.0.0.1', port, timeout=120); c.request(m, p, body=b, headers=H); r = c.getresponse(); r.read(); c.close()
N = int(os.environ.get('N', '5')); IDLE = float(os.environ.get('IDLE', '0'))
for i in ids:
    k = [x for x in reqs if x.endswith(i)][0]; m, p, b = reqs[k]
    send(m, p, b); send(m, p, b)
    data = f'{out}/{i}.data'
    pr = subprocess.Popen(['perf', 'record', '-e', 'page-faults', '-c', '1', '--call-graph', 'dwarf,16384', '-p', str(pid), '-o', data], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(0.5)
    for _ in range(N): time.sleep(IDLE); send(m, p, b)
    pr.send_signal(signal.SIGINT); pr.wait()
    rep = subprocess.run(['perf', 'report', '-i', data, '--stdio', '--no-children', '-G', '--percent-limit', '3', '--max-stack', '30'], capture_output=True, text=True).stdout
    open(f'{out}/{i}.txt', 'w').write(rep); os.remove(data)
    print('done', i, flush=True)
