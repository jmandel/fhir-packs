#!/usr/bin/env python3
"""Time a few fixed requests one at a time on a kept-alive connection.
usage: probe.py BASE [N] [name ...]    prints lowest-highest of three round medians (ms) per request kind, N requests a round
With PROBE_PID=<server pid> it also prints the server's CPU time per request (user+system from /proc/PID/stat).
The requests are the first entries of task 56 lists plus two floors (metadata, unknown-system validate)."""
import http.client, os, sys, time, statistics, urllib.parse
base = sys.argv[1]
N = int(sys.argv[2]) if len(sys.argv) > 2 else 2000
REQ = {
    "unknown-route": "/Nope",
    "metadata": "/metadata",
    "vc-unknown-system": "/CodeSystem/$validate-code?url=http%3A%2F%2Fexample.org%2Fnone&code=1",
    "LK03 small lookup": "/CodeSystem/$lookup?system=http%3A%2F%2Fterminology.hl7.org%2FCodeSystem%2Fservice-type&code=560&version=1.1.1",
    "LK01 snomed lookup": "/CodeSystem/$lookup?system=http%3A%2F%2Fsnomed.info%2Fsct&code=358241006",
    "LK02 loinc lookup": "/CodeSystem/$lookup?system=http%3A%2F%2Floinc.org&code=39054-2",
    "LK02g loinc part lookup": "/CodeSystem/$lookup?system=http%3A%2F%2Floinc.org&code=LP124711-5",
    "LK04 rxnorm lookup": "/CodeSystem/$lookup?system=http%3A%2F%2Fwww.nlm.nih.gov%2Fresearch%2Fumls%2Frxnorm&code=1190608",
    "VC01 snomed validate": "/ValueSet/$validate-code?url=http%3A%2F%2Fsnomed.info%2Fsct%3Ffhir_vs&system=http%3A%2F%2Fsnomed.info%2Fsct&code=879916008",
    "VC02 validate+display": "/ValueSet/$validate-code?url=http%3A%2F%2Fsnomed.info%2Fsct%3Ffhir_vs&system=http%3A%2F%2Fsnomed.info%2Fsct&code=92041000087100&display=Adult%20gastroenterology",
    "VC03 validate is-a": "/ValueSet/$validate-code?url=http%3A%2F%2Fsnomed.info%2Fsct%3Ffhir_vs%3Disa%2F404684003&system=http%3A%2F%2Fsnomed.info%2Fsct&code=250895007",
    "SS01 subsumes": "/CodeSystem/$subsumes?system=http%3A%2F%2Fsnomed.info%2Fsct&codeA=426191007&codeB=233854003",
    "CM01 implicit map": "/ConceptMap/$translate?url=http%3A%2F%2Fsnomed.info%2Fsct%3Ffhir_cm%3D900000000000526001&system=http%3A%2F%2Fsnomed.info%2Fsct&code=170395004&target=http%3A%2F%2Fsnomed.info%2Fsct",
    "CM02 map": "/ConceptMap/$translate?url=http%3A%2F%2Fhl7.org%2Ffhir%2FConceptMap%2Fsc-medicationdispense-status&system=http%3A%2F%2Fterminology.hl7.org%2FCodeSystem%2Fmedicationdispense-status&code=on-hold&target=http%3A%2F%2Fhl7.org%2Ffhir%2Fresource-status",
}
want = sys.argv[3:] or list(REQ)
u = urllib.parse.urlparse(base)
c = http.client.HTTPConnection(u.hostname, u.port, timeout=30)
hdr = {"Accept": "application/fhir+json"}
out = {k: [] for k in want}
size = {}
pid = os.environ.get("PROBE_PID")
tick = os.sysconf("SC_CLK_TCK")
cpu = {k: 0.0 for k in want}


def cpu_s():
    f = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return (int(f[11]) + int(f[12])) / tick


for rnd in range(3):
    for k in want:
        path = u.path.rstrip("/") + REQ[k]
        ts = []
        c0 = cpu_s() if pid else 0
        for _ in range(N):
            t0 = time.perf_counter()
            c.request("GET", path, headers=hdr)
            r = c.getresponse()
            d = r.read()
            ts.append(time.perf_counter() - t0)
        size[k] = (r.status, len(d))
        if pid:
            cpu[k] += cpu_s() - c0
        out[k].append(statistics.median(ts) * 1000)
for k in want:
    extra = f"  server cpu {cpu[k] * 1000 / (3 * N):.3f} ms/req" if pid else ""
    print(f"{k:28s} {min(out[k]):.3f}-{max(out[k]):.3f} ms  status {size[k][0]} bytes {size[k][1]}{extra}")
