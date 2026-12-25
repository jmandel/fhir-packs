#!/usr/bin/env python3
"""stmts.py DB CODE [sct|other] -> time each statement read_facts runs for one code (ms, median of 2000), rows returned"""
import sqlite3, sys, time, statistics, json
db = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True); code = sys.argv[2]; sct = sys.argv[3] == "sct"
db.execute("PRAGMA mmap_size=268435456")
cid = db.execute("SELECT concept_id FROM concept WHERE code=?", (code,)).fetchone()[0]
IDS = "(SELECT value FROM json_each(?1))"
ids = json.dumps([cid]); codes = json.dumps([code])
order = "d.concept_id,d.rank,d.designation_id" if sct else "d.concept_id,d.designation_id"
S = {
 "core by code (json_each)": (f"SELECT concept_id,code,display,definition,active FROM concept WHERE code IN {IDS}", codes),
 "core by code (=)": ("SELECT concept_id,code,display,definition,active FROM concept WHERE code=?1", code),
 "designations (json_each)": (f"SELECT d.concept_id,d.language,d.term,u.system,u.code,u.display,d.rank,d.designation_id FROM designation d LEFT JOIN designation_use u ON u.use_id=d.use_id WHERE d.concept_id IN {IDS} AND d.active=1 ORDER BY {order}", ids),
 "designations (=)": (f"SELECT d.concept_id,d.language,d.term,u.system,u.code,u.display,d.rank,d.designation_id FROM designation d LEFT JOIN designation_use u ON u.use_id=d.use_id WHERE d.concept_id=?1 AND d.active=1 ORDER BY {order}", cid),
 "links": ((f"SELECT l.source_id,p.code,t.code,t.display,attr.display FROM concept_link l JOIN property_def p USING(property_id) JOIN concept t ON t.concept_id=l.target_id LEFT JOIN concept attr ON attr.code=p.code LEFT JOIN link_order o USING(source_id,property_id,group_id,target_id,active) WHERE l.source_id IN {IDS} AND l.active=1 ORDER BY l.source_id,o.seq" if sct else f"SELECT l.source_id,p.code,t.code,t.display,NULL FROM concept_link l JOIN property_def p USING(property_id) JOIN concept t ON t.concept_id=l.target_id WHERE l.source_id IN {IDS} AND l.active=1 ORDER BY l.source_id,l.property_id,l.group_id,t.code"), ids),
 "literals": (f"SELECT l.concept_id,p.code,p.fhir_type,cast(l.value as text),a.display FROM concept_literal l JOIN property_def p USING(property_id) LEFT JOIN concept a ON a.code=p.code AND p.code GLOB '[0-9]*' WHERE l.concept_id IN {IDS} AND l.active=1 ORDER BY l.concept_id,l.property_id,l.value", ids),
 "external_map": ("SELECT system,version,code,display,equivalence FROM external_map WHERE concept_id=(SELECT concept_id FROM concept WHERE code=?) ORDER BY system,code", code),
}
if sct:
    S["dialect"] = (f"SELECT d.concept_id,r.code,d.term FROM designation d JOIN designation_acceptability a USING(designation_id) JOIN concept r ON r.concept_id=a.refset_id JOIN concept p ON p.concept_id=a.acceptability_id JOIN designation_use u ON u.use_id=d.use_id WHERE d.concept_id IN {IDS} AND d.active=1 AND u.code='900000000000013009' AND p.code='900000000000548007' AND r.code IN ('900000000000508004','900000000000509007') ORDER BY d.designation_id", ids)
    S["retired designations"] = ("SELECT d.language,d.term,u.system,u.code,u.display FROM designation d JOIN concept c USING(concept_id) JOIN designation_use u USING(use_id) WHERE c.code=? AND d.active=0 AND u.code IN ('900000000000003001','900000000000013009') ORDER BY d.rank,d.designation_id", code)
    del S["external_map"]
for name, (sql, arg) in S.items():
    try:
        ts = []
        for _ in range(2000):
            t = time.perf_counter(); rows = db.execute(sql, (arg,)).fetchall(); ts.append(time.perf_counter() - t)
        print(f"{name:28s} {statistics.median(ts)*1000:.4f} ms rows {len(rows)}")
        if "-v" in sys.argv:
            for r in db.execute("EXPLAIN QUERY PLAN " + sql, (arg,)): print("     ", r[3])
    except Exception as e: print(name, "ERR", e)
