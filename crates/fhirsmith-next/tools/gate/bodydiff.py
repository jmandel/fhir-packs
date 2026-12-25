# usage: bodydiff.py A_DIR B_DIR -- compare candidate/responses.ndjson.gz bodies call by call,
# ignoring expansion identifier/timestamp, uuids, generated ids, and diagnostics timings
import gzip, json, re, sys
def load(d):
    out = {}
    with gzip.open(f'{d}/candidate/responses.ndjson.gz', 'rt') as f:
        for line in f:
            r = json.loads(line); out[r['n']] = r
    return out
uuid = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}')
def norm(v):
    if isinstance(v, dict):
        return {k: ('<ts>' if k in ('timestamp', 'date') and isinstance(x, str) and 'T' in x else norm(x)) for k, x in v.items()}
    if isinstance(v, list): return [norm(x) for x in v]
    if isinstance(v, str):
        v = uuid.sub('<uuid>', v).replace('127.0.0.1:19896', '127.0.0.1:19886')
        v = re.sub(r'in \d+ microseconds', 'in N microseconds', v)
        return v
    return v
a, b = load(sys.argv[1]), load(sys.argv[2])
keys = sorted(set(a) | set(b))
diff = [n for n in keys if norm({k: v for k, v in a.get(n, {}).items() if k != 'ms'}) != norm({k: v for k, v in b.get(n, {}).items() if k != 'ms'})]
print(f'calls: A {len(a)}, B {len(b)}, union {len(keys)}; differing after normalisation: {len(diff)}')
for n in diff[:20]:
    print(' ', n, json.dumps(a.get(n))[:300], '\n   ->', json.dumps(b.get(n))[:300])
