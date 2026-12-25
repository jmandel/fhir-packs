"""Task 112 answer summaries: task 56's (benchmarks/task56/lib56.py) for its cases, unchanged, plus summaries for the
new cases, chosen per case in RULES.md. `summarize(case, op, status, body)`; `compare(case, op, wire, oracle, summary)`."""
import hashlib, json, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "task56"))
import lib56
from lib56 import Client, op_of  # noqa: F401  (re-exported for run112.py)

NEW = {"TR01", "BV01", "BV02", "SR01", "SR02", "SR03", "MD01", "MD02", "LP01", "LP02", "EE01", "EE02", "EE03", "VR01",
       "OM01", "OM02", "UN01", "UN02"}


def _val(p):
    return lib56._val(p)


def _digest(x):
    return hashlib.sha256(json.dumps(x, sort_keys=True).encode()).hexdigest()[:16]


def summarize(case, op, status, data):
    s = lib56.summarize(op, status, data)
    if case not in NEW or s.get("status") is None or s.get("unparsed") or s["status"] >= 400:
        return s
    j = json.loads(data)
    if case in ("BV01", "BV02"):
        rows = []
        for p in j.get("parameter") or []:
            if p.get("name") == "validation":
                inner = {q.get("name"): _val(q) for q in (p.get("resource") or {}).get("parameter") or []}
                rows.append([inner.get("result"), inner.get("display")])
        s["results"] = rows
    elif case in ("SR01", "SR02", "SR03"):
        s["ordered"] = [f"{(e.get('resource') or {}).get('url')}|{(e.get('resource') or {}).get('version')}"
                        for e in j.get("entry") or []]
    elif case == "VR01":
        s["expansions"] = sorted(_digest([[c.get("system"), c.get("code"), c.get("display")]
                                          for c in ((e.get("resource") or {}).get("expansion") or {}).get("contains") or []])
                                 for e in j.get("entry") or [])
    elif case == "MD01":
        rest = (j.get("rest") or [{}])[0]
        s["capabilities"] = sorted([r.get("type"), sorted(i.get("code") for i in r.get("interaction") or []),
                                    sorted(o.get("name") for o in r.get("operation") or [])] for r in rest.get("resource") or [])
        s["operations"] = sorted(o.get("name") for o in rest.get("operation") or [])
    elif case == "MD02":
        s["code_systems"] = sorted([c.get("uri"), sorted(v.get("code") or "" for v in c.get("version") or [])]
                                   for c in j.get("codeSystem") or [])
    elif case in ("LP01", "LP02"):
        props = []
        for p in j.get("parameter") or []:
            if p.get("name") == "property":
                parts = {q.get("name"): _val(q) for q in p.get("part") or []}
                props.append(json.dumps([parts.get("code"), parts.get("value")], sort_keys=True))
        s["properties"] = sorted(props)
    elif case == "EE01":
        rows = []

        def walk(cs):
            for c in cs or []:
                rows.append([c.get("code"), sorted(json.dumps([d.get("language"), d.get("value")]) for d in c.get("designation") or [])])
                walk(c.get("contains"))
        walk((j.get("expansion") or {}).get("contains"))
        s["designations"] = _digest(sorted(rows))
    return s


def klass(case, op, s):
    if case in ("BV01", "BV02") and s.get("status") == 200:
        return "full" if s.get("results") else "empty"
    if case in ("MD01", "MD02", "LP01", "LP02") and s.get("status") == 200:
        return "full"
    if case == "EE03" and s.get("status") == 200:
        return "full" if s.get("total") else "empty"
    return lib56.klass(op, s)


def compare(case, op, wire, o, s):
    k = lib56.compare(op, wire, o, s)
    if case not in NEW or k or s.get("status") is None or s["status"] >= 400:
        return k
    for key, kind in (("results", "results"), ("ordered", "order"), ("expansions", "expansion rows"),
                      ("capabilities", "capabilities"), ("operations", "capabilities"), ("code_systems", "code systems"),
                      ("properties", "properties"), ("designations", "designations")):
        if key in o and o.get(key) != s.get(key):
            k.append(kind)
    return k
