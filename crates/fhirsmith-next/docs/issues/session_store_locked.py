#!/usr/bin/env python3
"""Clients that upload a small CodeSystem with each $validate-code, on one or on all four endpoints.
repro.py BASE SECONDS CLIENTS_PER_ENDPOINT ENDPOINT..."""
import sys, json, time, threading, http.client, collections, urllib.parse
base, secs, n, eps = sys.argv[1], float(sys.argv[2]), int(sys.argv[3]), sys.argv[4:]
u = urllib.parse.urlparse(base); H = {'Content-Type': 'application/fhir+json', 'Accept': 'application/fhir+json'}
out = collections.Counter(); times = collections.defaultdict(list); bad = []; end = time.time() + secs
def post(c, path, body, extra={}):
    c.request('POST', path, json.dumps(body), {**H, **extra}); r = c.getresponse(); return r.status, r.headers, r.read()
def client(ep, k):
    c = http.client.HTTPConnection(u.hostname, u.port, timeout=60); i = 0
    st, h, b = post(c, f'/{ep}/$cache-control', {'resourceType': 'Parameters', 'parameter': [{'name': 'mode', 'valueCode': 'start'}]})
    if st != 200: bad.append((ep, st, b[:300])); out[ep, st] += 1; return
    cid = h['x-cache-id']
    while time.time() < end:
        i += 1; url = f'http://example.org/{ep}/{k}/{i}'
        cs = {'resourceType': 'CodeSystem', 'url': url, 'status': 'active', 'content': 'complete', 'concept': [{'code': f'c{j}', 'display': 'x' * 60} for j in range(200)]}
        t = time.time()
        st, h, b = post(c, f'/{ep}/CodeSystem/$validate-code', {'resourceType': 'Parameters', 'parameter': [
            {'name': 'url', 'valueUri': url}, {'name': 'code', 'valueCode': 'c1'}, {'name': 'tx-resource', 'resource': cs}]}, {'X-Cache-Id': cid})
        times[ep].append(time.time() - t); out[ep, st] += 1
        if st != 200: bad.append((ep, st, b[:300]))
T = [threading.Thread(target=client, args=(e, f'{time.time_ns()}-{k}')) for e in eps for k in range(n)]
[t.start() for t in T]; [t.join() for t in T]
for e in eps:
    a = sorted(times[e]) or [0]; print(f'{e}: {len(times[e])} requests, status {({s: c for (x, s), c in out.items() if x == e})}, median {a[len(a)//2]*1000:.0f} ms, longest {a[-1]:.2f} s')
for b in bad[:2]: print(b)
