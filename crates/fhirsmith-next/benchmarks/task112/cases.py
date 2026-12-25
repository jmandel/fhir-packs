#!/usr/bin/env python3
"""Task 112: request lists for the cases task 56 never timed.
usage: cases.py MANIFEST_A TASK56_LISTS.json.gz OMOP_DB UNII_DB OUT.json

Writes {"seed", "lists": [{"case", "pool", "unique", "L", "L2"}]} in task 56's list format (benchmarks/task56/RULES.md):
the unique requests of a case are sorted, shuffled with random.Random("task112-2026-11-25|<pool>|<case>") and cut into
two disjoint lists L and L2 of n = min(100, floor(unique / 2)) requests. Exceptions, named in RULES.md: MD01 and MD02
have one distinct request, so L and L2 are 20 copies of it.

Pools: "new" cases run on the task 56 shared catalog (MANIFEST_A); "light" cases on the OMOP + UNII catalog.
Inputs come only from installed content: the codes of task 56's own lists (both pools), the packages of MANIFEST_A,
the OMOP and UNII edition files (read-only, immutable)."""
import gzip, json, random, sqlite3, sys, urllib.parse
from pathlib import Path

SEED = "task112-2026-11-25"
SCT, LOINC = "http://snomed.info/sct", "http://loinc.org"
OMOP, UNII = "https://fhir-terminology.ohdsi.org", "http://fdasis.nlm.nih.gov"
man, t56, omop_db, unii_db, out = sys.argv[1:6]
manifest = json.load(open(man))
t56 = json.load(gzip.open(t56))["lists"]


def q(path, **params):
    return {"path": path + "?" + urllib.parse.urlencode(params)}


def post(path, *params):
    body = {"resourceType": "Parameters", "parameter": list(params)}
    return {"method": "POST", "path": path, "body": json.dumps(body, separators=(",", ":")),
            "headers": {"Content-Type": "application/fhir+json"}}


def p(name, **v):
    return dict(name=name, **v)


def codes_of(case):
    """the distinct `code` parameters of task 56's lists of a case, both pools, sorted"""
    found = set()
    for l in t56:
        if l["case"] == case:
            for w in l["L"] + l["L2"]:
                c = urllib.parse.parse_qs(urllib.parse.urlparse(w["path"]).query).get("code")
                if c:
                    found.add(c[0])
    return sorted(found)


def isa_concepts():
    """the SNOMED CT concepts of task 56's EX01 implicit is-a value sets (`?fhir_vs=isa/<concept>`)"""
    found = set()
    for l in t56:
        if l["case"] == "EX01":
            for w in l["L"] + l["L2"]:
                u = urllib.parse.parse_qs(urllib.parse.urlparse(w["path"]).query)["url"][0]
                found.add(u.split("fhir_vs=isa/")[1])
    return sorted(found)


def package_resources():
    for d in manifest["resources"]:
        d = Path(d if isinstance(d, str) else d["path"]) / "package"
        for f in sorted(d.glob("*.json")):
            if f.name in ("package.json", ".index.json"):
                continue
            try:
                r = json.loads(f.read_text())
            except Exception:
                continue
            if isinstance(r, dict) and r.get("resourceType") in ("ValueSet", "ConceptMap", "CodeSystem"):
                yield d.parent.name, r


resources = list(package_resources())
cases = {}

# TR01 $translate without a map url: the server finds the maps (translate.js providesTranslation over every map)
tr = set()
for pkg, r in resources:
    if r["resourceType"] != "ConceptMap":
        continue
    for g in r.get("group", []):
        if g.get("source") and g.get("target"):
            for e in g.get("element", []):
                if e.get("code"):
                    tr.add((g["source"], e["code"], g["target"]))
cases["TR01"] = [q("/ConceptMap/$translate", system=s, code=c, targetsystem=t) for s, c, t in sorted(tr)]

# BV01 / BV02 CodeSystem $batch-validate-code with 10 and 50 entries, SNOMED CT and LOINC codes of task 56's lookups
sct, loinc = codes_of("LK01"), codes_of("LK02")
mixed = [(SCT, c) for c in sct] + [(LOINC, c) for c in loinc]


def batches(size, count, name):
    r = random.Random(f"{SEED}|batch|{name}")
    made = []
    for _ in range(count):
        entries = r.sample(mixed, size)
        made.append(post("/CodeSystem/$batch-validate-code", *[
            p("validation", resource={"resourceType": "Parameters", "parameter": [p("system", valueUri=s), p("code", valueCode=c)]})
            for s, c in entries]))
    return made


cases["BV01"] = batches(10, 400, "BV01")
cases["BV02"] = batches(50, 400, "BV02")

# SR01 ValueSet search by name word; SR02 every ValueSet sorted by name, one page at an offset; SR03 text search
words = set()
for pkg, r in resources:
    if r["resourceType"] == "ValueSet":
        for w in "".join(ch if ch.isalnum() else " " for ch in r.get("name", "")).split():
            if len(w) >= 4:
                words.add(w.lower())
words = sorted(words)
cases["SR01"] = [q("/ValueSet", name=w, _count="20", _elements="url,version,name") for w in words]
n_vs = sum(1 for _, r in resources if r["resourceType"] == "ValueSet")
cases["SR02"] = [q("/ValueSet", _sort="name", _count="50", _offset=str(o), _elements="url,version,name") for o in range(0, n_vs, 50)]
cases["SR03"] = [q("/ValueSet", text=w, _count="20", _elements="url,version") for w in words]

# MD01 / MD02 metadata (one distinct request each)
cases["MD01"] = [{"path": "/metadata"}]
cases["MD02"] = [{"path": "/metadata?mode=terminology"}]

# LP01 LOINC $lookup with ten properties; LP02 SNOMED CT $lookup with six properties
LPROPS = ["COMPONENT", "PROPERTY", "TIME_ASPCT", "SYSTEM", "SCALE_TYP", "METHOD_TYP", "CLASS", "STATUS", "ORDER_OBS", "CLASSTYPE"]
SPROPS = ["parent", "child", "inactive", "moduleId", "normalForm", "normalFormTerse"]


def lookup(system, code, props):
    return {"path": "/CodeSystem/$lookup?" + urllib.parse.urlencode([("system", system), ("code", code)] + [("property", x) for x in props])}


cases["LP01"] = [lookup(LOINC, c, LPROPS) for c in loinc]
cases["LP02"] = [lookup(SCT, c, SPROPS) for c in sct]


# EE01 is-a expansion with designations; EE02 with displayLanguage en-GB; EE03 count=0 (total only)
def isa(concept, **extra):
    return q("/ValueSet/$expand", url=f"{SCT}?fhir_vs=isa/{concept}", **extra)


isas = isa_concepts()
cases["EE01"] = [isa(c, includeDesignations="true", count="20") for c in isas]
cases["EE02"] = [isa(c, displayLanguage="en-GB", count="50") for c in isas]
cases["EE03"] = [isa(c, count="0") for c in isas]

# VR01 search by url of a VSAC value set whose package copy has an expansion: whole resources, expansion rows included
vr = sorted(r["url"] for pkg, r in resources if pkg.startswith("us.nlm.vsac#") and r["resourceType"] == "ValueSet"
            and r.get("compose") and (r.get("expansion") or {}).get("contains"))
cases["VR01"] = [q("/ValueSet", url=u) for u in vr]


def concepts(db, system):
    with sqlite3.connect(f"file:{db}?mode=ro&immutable=1", uri=True) as d:
        return d.execute("select c.code, c.display from concept c join code_system s using(cs_id) "
                         "where s.served = 1 and s.uri = ? order by c.code", (system,)).fetchall()


light = {}
om, un = concepts(omop_db, OMOP), concepts(unii_db, UNII)
light["OM01"] = [q("/CodeSystem/$lookup", system=OMOP, code=c) for c, _ in om]
light["OM02"] = [q("/CodeSystem/$validate-code", url=OMOP, code=c, display=d or "") for c, d in om]
light["UN01"] = [q("/CodeSystem/$lookup", system=UNII, code=c) for c, _ in un]
light["UN02"] = [q("/CodeSystem/$validate-code", url=UNII, code=c, display=d or "") for c, d in un]

lists = []
for pool, group in (("new", cases), ("light", light)):
    for case, wires in group.items():
        uniq = sorted({json.dumps(w, sort_keys=True) for w in wires})
        if len(uniq) == 1:
            L = L2 = [json.loads(uniq[0])] * 20
        else:
            random.Random(f"{SEED}|{pool}|{case}").shuffle(uniq)
            n = min(100, len(uniq) // 2)
            L, L2 = [json.loads(x) for x in uniq[:n]], [json.loads(x) for x in uniq[n:2 * n]]
        lists.append({"case": case, "pool": pool, "unique": len(uniq), "L": L, "L2": L2})
        print(pool, case, "unique", len(uniq), "n", len(L), file=sys.stderr)
json.dump({"seed": SEED, "lists": lists}, open(out, "w"))
