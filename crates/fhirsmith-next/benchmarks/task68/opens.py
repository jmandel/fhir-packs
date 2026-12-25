#!/usr/bin/env python3
"""opens.py BASE CLIENTS N: N requests per client (index into PATHS, or mix = SNOMED, RxNorm and LOINC lookups in turn) with the timing header; count requests that opened a reader and what it cost."""
import http.client, sys, threading, time, urllib.parse, statistics, re
base, K, N = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
u = urllib.parse.urlparse(base)
PATHS = ["/CodeSystem/$lookup?system=http%3A%2F%2Fsnomed.info%2Fsct&code=358241006", "/CodeSystem/$lookup?system=http%3A%2F%2Fwww.nlm.nih.gov%2Fresearch%2Fumls%2Frxnorm&code=1190608","/ValueSet/$validate-code?url=http%3A%2F%2Fsnomed.info%2Fsct%3Ffhir_vs&system=http%3A%2F%2Fsnomed.info%2Fsct&code=92041000087100&display=Adult%20gastroenterology",
         "/CodeSystem/$lookup?system=http%3A%2F%2Floinc.org&code=39054-2"]
res = []
def run(k):
    c = http.client.HTTPConnection(u.hostname, u.port, timeout=30)
    for i in range(N):
        t0 = time.perf_counter()
        c.request("GET", u.path + (PATHS[int(sys.argv[4])] if len(sys.argv) > 4 and sys.argv[4] != "mix" else [PATHS[0], PATHS[1], PATHS[3]][(i + k) % 3]), headers={"Accept": "application/fhir+json", "x-fhirsmith-timing": "1"})
        r = c.getresponse(); r.read()
        assert r.status == 200, r.status
        res.append(((time.perf_counter() - t0) * 1e3, r.getheader("server-timing") or ""))
ts = [threading.Thread(target=run, args=(k,)) for k in range(K)]
[t.start() for t in ts]; [t.join() for t in ts]
print("example header:", res[-1][1])
op = []
for ms, h in res:
    m = re.search(r"open;dur=([0-9.]+)", h)
    if m and float(m.group(1)) > 0: op.append((float(m.group(1)), ms))
print(f"{K} clients, {len(res)} requests, median {statistics.median(r[0] for r in res):.3f} ms; opened a reader in {len(op)} requests",
      (f"; open cost median {statistics.median(o[0] for o in op):.3f} ms, those requests median {statistics.median(o[1] for o in op):.3f} ms" if op else ""))
