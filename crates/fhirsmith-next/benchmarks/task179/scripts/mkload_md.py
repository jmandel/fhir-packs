#!/usr/bin/env python3
# prints the markdown tables of the load report from task 171's results.json (before) and task 179's load.json (main)
import json, os, sys
o = json.load(open(os.path.expanduser('~/hobby/fhirsmith-next/benchmarks/task171/results.json')))
n = json.load(open(os.path.expanduser('~/hobby/.agent-scratch/fhirsmith-next/task179/load.json')))
f = lambda x: f'{x:,.0f}'
def sc(c): return f"{f(c['ok_rps'])}/s, {c['ms']['p50']:.1f} / {c['ms']['p99']:.1f} ms, {c['cores']:.1f}"
for mix in ('cheap', 'expand', 'replay'):
    print(f'\n**{mix}**\n\n| Connections | Rust main | Rust before the round | JS single | JS cluster |\n|---:|---|---|---|---|')
    for c in (1, 4, 16, 64, 256):
        print(f"| {c} | {sc(n['scale'][f'rs/{mix}/{c}'])} | {sc(o['scale'][f'rs/{mix}/{c}'])} | {sc(o['scale'][f'js/{mix}/{c}'])} | {sc(o['scale'][f'jsc/{mix}/{c}'])} |")
def hs(c): return f"{f(c['rps'])}/s, {c['ms']['p50']:.1f} / {c['ms']['p95']:.1f} ms"
tests = ['FS01','LK01','LK02','LK03','LK04','LK05','VC01','VC02','VC03','EX01','EX02','EX03','EX04','EX05','EX06','EX07','EX08','SS01','CM01','CM02']
for v in (1, 10, 50):
    print(f"\n**{v} user{'s' if v > 1 else ''}**\n\n| Test | Rust main | Rust before the round | JS single | JS cluster | Cores (Rust main / before / single / cluster) |\n|---|---|---|---|---|---|")
    for t in tests:
        k = lambda s, d: d['hs'][f'{s}/{t}/{v}']
        print(f"| {t} | {hs(k('rs', n))} | {hs(k('rs', o))} | {hs(k('js', o))} | {hs(k('jsc', o))} | "
              f"{k('rs', n)['cores']:.1f} / {k('rs', o)['cores']:.1f} / {k('js', o)['cores']:.1f} / {k('jsc', o)['cores']:.1f} |")
