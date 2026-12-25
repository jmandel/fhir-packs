#!/usr/bin/env python3
"""Convert FHIRsmith's WHO ICD-11 database into one tx-terminology/1 file per system.

Reads the importer database read-only and writes <dest>/icd11-<system>-<release><suffix>.db for
MMS, ICF and the Foundation. See docs/icd11-editions.md for where each WHO table goes. The index tables
are built by the JS index builder of the checkout given with --js (tools/tx_terminology.py).

    python3 -I tools/convert_icd11_editions.py SOURCE DEST --js JS_CHECKOUT [--systems mms,icf] [--suffix=-t1]
"""
import argparse
import contextlib
import hashlib
import json
from pathlib import Path
import sqlite3
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from tx_terminology import Writer, id_value  # noqa: E402

SCHEMA = "http://id.who.int/icd/schema"
FOUNDATION = "http://id.who.int/icd/entity"
# code_system.name, as cs-icd11.js's provider name() and export-icd11-codesystem.js give it
NAMES = {"mms": "ICD11MMS", "icf": "ICD11ICF", "foundation": "ICD11FOUNDATION"}
# CodeSystem.name of the resource the catalog lists, as cs-icd11.js's factory name() gives it
RESOURCE_NAMES = {"mms": "ICD-11 MMS", "icf": "ICD-11 ICF", "foundation": "ICD-11 Foundation"}
CONCEPT_PROPERTIES = "http://hl7.org/fhir/concept-properties"
# literal properties: (code, uri, fhir_type)
LITERALS = [
    ("code", f"{SCHEMA}/entityId", "code"),
    ("classificationCode", f"{SCHEMA}/code", "code"),
    ("classKind", f"{SCHEMA}/classKind", "code"),
    ("notSelectable", f"{CONCEPT_PROPERTIES}#notSelectable", "boolean"),
    ("residual", f"{SCHEMA}/residual", "code"),
    ("blockId", f"{SCHEMA}/blockId", "string"),
    ("codeRange", f"{SCHEMA}/codeRange", "string"),
    ("browserUrl", f"{SCHEMA}/browserUrl", "string"),
]
# properties $lookup returns only when named
NAMED = {"child", "browserUrl", "residual"}
AXIS_FIELDS = [{"name": "axis", "type": "s"}, {"name": "axisCode", "type": "s"}, {"name": "required", "type": "i"},
               {"name": "allowMultiple", "type": "s"}, {"name": "valueSet", "type": "s"}]
ROOT_FIELDS = [{"name": "root", "type": "c", "target": True}, {"name": "axisSeq", "type": "i"}]


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 22), b""):
            h.update(block)
    return h.hexdigest()


def number_dag(rows, parents):
    """Topological depth-first numbering (sqlite-v2 numbering.js): a concept is numbered when the
    last of its parents is, children in WHO order, roots in source id order."""
    children = {}
    remaining = {r: 0 for r in rows}
    for child, parent, seq in parents:
        children.setdefault(parent, []).append((seq, child))
        remaining[child] += 1
    for kids in children.values():
        kids.sort()
    order = []
    placed = set()
    for root in sorted(r for r, n in remaining.items() if n == 0):
        order.append(root)
        placed.add(root)
        stack = [iter(children.get(root, ()))]
        while stack:
            nxt = next(stack[-1], None)
            if nxt is None:
                stack.pop()
                continue
            child = nxt[1]
            remaining[child] -= 1
            if remaining[child]:
                continue
            order.append(child)
            placed.add(child)
            stack.append(iter(children.get(child, ())))
    reached = len(order)
    order.extend(sorted(r for r in rows if r not in placed))
    return order, reached


def convert(src, system_code, dest, source_info, js, upstream_order=False):
    t0 = time.time()
    sid, url, version, title, is_tree = src.execute(
        "SELECT id,url,version,title,is_tree FROM system WHERE code=?", (system_code,)).fetchone()
    titles = dict(src.execute("SELECT lang,title FROM system_title WHERE system=?", (sid,)).fetchall())
    bare = system_code != "foundation"
    cols = "id,entity_id,uri,code,class_kind,selectable,residual,block_id,code_range,source_uri,browser_url,lft"
    rows = {r[0]: r for r in src.execute(f"SELECT {cols} FROM concept WHERE system=?", (sid,))}
    parents = src.execute("SELECT p.child,p.parent,p.seq FROM concept_parent p JOIN concept c ON c.id=p.child "
                          "WHERE c.system=?", (sid,)).fetchall()
    if is_tree:
        order = sorted(rows, key=lambda r: rows[r][11])
        reached = len(order)
    else:
        order, reached = number_dag(list(rows), parents)
    new = {old: k + 1 for k, old in enumerate(order)}
    n = len(order)

    w = Writer(dest, js)
    db = w.db
    resource = {"resourceType": "CodeSystem", "id": f"x-icd11-{system_code}", "url": url, "version": version,
                "name": RESOURCE_NAMES[system_code], "title": title, "status": "active", "content": "complete"}
    db.execute("INSERT INTO code_system (cs_id,uri,version,name,title,description,content,case_sensitive,"
               "hierarchy_meaning,default_language,compositional,served,concept_count,active_count,resource) "
               "VALUES (1,?,?,?,?,?,'complete',1,'is-a','en',?,1,?,?,?)",
               (url, version, NAMES[system_code], title, title, 1 if bare else 0, n, n,
                json.dumps(resource, ensure_ascii=False)))
    w.meta["titles"] = json.dumps(titles, ensure_ascii=False, sort_keys=True)
    w.behaviour("lookupName", "title")
    w.behaviour("preferredForLanguage", True)
    w.behaviour("aliasExtension", f"{SCHEMA}/extension/classificationCode")
    if upstream_order:
        # Match upstream JS cs-icd11.js iteration and search tie-break order (COALESCE(c.lft, c.id))
        # when the server enables fhirsmith_expansion_order, while keeping tree/DAG concept.id numbering.
        w.behaviour("expansionOrder", "stored")
    if bare:
        w.behaviour("grammar", "icd11")
        w.behaviour("aliasProperty", "classificationCode")

    parent = w.property("parent", "link", uri=f"{CONCEPT_PROPERTIES}#parent", display="Parent", subsumption=1,
                        by_target=1)
    w.property("child", "link", uri=f"{CONCEPT_PROPERTIES}#child", display="Child", inverse_of=parent,
               filterable=0, report="named")
    pid = {}
    for code, uri, ty in LITERALS:
        report = "named" if code in NAMED else "always" if bare and code == "classificationCode" else None
        pid[code] = w.property(code, "literal", uri=uri, fhir_type=ty, report=report)
    short = w.property("shortCode", "identifier", uri=f"{SCHEMA}/code", filterable=0)
    source = w.property("source", "literal", uri=f"{SCHEMA}/source", fhir_type="Coding", filterable=0)
    axis_rel = w.property("postcoordinationAxis", "record", fields=AXIS_FIELDS, filterable=0)
    root_rel = w.property("postcoordinationRoot", "record", fields=ROOT_FIELDS, filterable=0)

    designations = {}
    for concept, lang, kind, value, seq, rowid in src.execute(
            "SELECT d.concept,d.lang,d.kind,d.value,d.seq,d.rowid FROM designation d JOIN concept c ON c.id=d.concept "
            "WHERE c.system=?", (sid,)):
        designations.setdefault(concept, []).append((lang, kind, value.strip(), seq, rowid))
    uses = {}
    concept_rows, item_rows, literal_rows, identifier_rows, map_rows = [], [], [], [], []
    foundation_titles = {}
    if bare:
        foundation_titles = dict(src.execute(
            "SELECT c.uri, d.value FROM concept c JOIN system s ON s.id=c.system JOIN designation d ON d.concept=c.id "
            "WHERE s.code='foundation' AND d.kind='title' AND d.lang='en' AND c.uri IN "
            "(SELECT source_uri FROM concept WHERE system=? AND source_uri IS NOT NULL) ORDER BY d.seq DESC", (sid,)))
    item_id = n
    codes = {}
    for old in order:
        r = rows[old]
        cid = new[old]
        code = r[1] if bare else r[2]
        codes[cid] = code
        ds = sorted(designations.get(old, []), key=lambda d: (d[0], d[3], d[4]))
        display = next((d[2] for d in ds if d[0] == "en" and d[1] == "title" and d[2]), None)
        concept_rows.append((cid, code, display))
        literals = [("code", code), ("classificationCode", r[3]), ("classKind", r[4]),
                    ("notSelectable", 1 if bare and not r[5] else None), ("residual", r[6]), ("blockId", r[7]),
                    ("codeRange", r[8]), ("browserUrl", r[10])]
        literal_rows.extend((cid, pid[p], 0, v, 1) for p, v in literals if v is not None and v != "")
        if r[3]:
            identifier_rows.append((short, id_value(r[3]), cid, 1))
        if r[9]:
            map_rows.append((cid, source, FOUNDATION, version, r[9], foundation_titles.get(r[9]), "relatedto"))
        # terms (titles preferred, no use; other WHO kinds with their use) in source order, then
        # one definition per language (kind 1, preferred, no use: not a designation)
        seen_def = set()
        definitions = []
        for lang, kind, value, _, _ in ds:
            if not value:
                continue
            if kind == "definition":
                if lang not in seen_def:
                    seen_def.add(lang)
                    definitions.append((cid, 1, lang, None, value, 1))
                continue
            use = None if kind == "title" else uses.setdefault(kind, len(uses) + 1)
            item_rows.append((cid, 0, lang, use, value, 1 if kind == "title" else 0))
        item_rows.extend(definitions)
    # item ids in concept order (the builder's rule)
    numbered = []
    for cid, kind, lang, use, text, preferred in item_rows:
        item_id += 1
        numbered.append((item_id, cid, kind, lang, use, text, preferred))
    db.executemany("INSERT INTO concept VALUES (?,1,?,1,?)", concept_rows)
    db.executemany("INSERT INTO item_use VALUES (?,?,?,NULL)", [(u, SCHEMA, k) for k, u in uses.items()])
    db.executemany("INSERT INTO item (id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) "
                   "VALUES (?,?,?,NULL,1,?,?,?,1,?,NULL)", numbered)
    link_rows = sorted({(new[child], parent, 0, new[par], 1): seq for child, par, seq in parents}.items())
    db.executemany("INSERT INTO link VALUES (?,?,?,?,?,?)", [k + (seq,) for k, seq in link_rows])
    db.executemany("INSERT OR IGNORE INTO literal VALUES (?,?,?,?,?)", sorted(literal_rows))
    db.executemany("INSERT INTO identifier VALUES (?,?,?,?)", sorted(identifier_rows, key=lambda r: (r[0], isinstance(r[1], str), r[1], r[2])))
    db.executemany("INSERT INTO mapping VALUES (?,?,?,?,?,?,?)", map_rows)

    # post-coordination axes and their roots (the scale ValueSets follow from these records)
    scales = src.execute("SELECT ps.id,ps.concept,ps.seq,ps.axis,ps.axis_name,ps.required,ps.allow_multiple,"
                         "ps.value_set_uri FROM pc_scale ps JOIN concept c ON c.id=ps.concept "
                         "WHERE c.system=? ORDER BY ps.concept,ps.seq", (sid,)).fetchall()
    roots = {}
    for scale, target, target_uri, seq in src.execute(
            "SELECT e.scale,e.target,e.target_uri,e.seq FROM pc_scale_entity e JOIN pc_scale ps ON ps.id=e.scale "
            "JOIN concept c ON c.id=ps.concept WHERE c.system=? ORDER BY e.scale,e.seq", (sid,)):
        roots.setdefault(scale, []).append((target, target_uri))
    prefix = url + "/"
    axis_rows, root_rows = [], []
    root_seq = {}
    unbound = 0
    for scale, concept, seq, axis, axis_name, required, allow, vs_url in scales:
        cid = new[concept]
        axis_rows.append((axis_rel, cid, seq, None, 1, json.dumps([axis, axis_name, required, allow, vs_url])))
        for target, target_uri in roots.get(scale, []):
            value = target_uri[len(prefix):] if target_uri.startswith(prefix) else target_uri
            k = root_seq.get(cid, 0)
            root_seq[cid] = k + 1
            if target in new and codes[new[target]] == value:
                root_rows.append((root_rel, cid, k, new[target], 1, json.dumps([seq])))
            else:
                # a root that is not a concept of this file: its code stays in fields
                unbound += 1
                root_rows.append((root_rel, cid, k, None, 1, json.dumps([seq, value])))
    db.executemany("INSERT INTO record VALUES (?,?,?,?,?,?)", sorted(axis_rows))
    db.executemany("INSERT INTO record VALUES (?,?,?,?,?,?)", sorted(root_rows))
    if upstream_order:
        source_walk = list(range(1, n + 1)) if is_tree else [new[old] for old in sorted(rows)]
        rank = [0] * (n + 1)
        for position, cid in enumerate(source_walk):
            rank[cid] = position
        w.order("walk", source_walk, reached=reached)
        w.order("rank", rank)
        w.order("ids", source_walk + [0])
    else:
        w.order("walk", list(range(1, n + 1)), reached=reached)
    summary = {"concepts": n, "activeConcepts": n, "reachedByWalk": reached, "items": len(numbered),
               "links": len(link_rows), "literals": len(literal_rows), "aliases": len(identifier_rows),
               "maps": len(map_rows), "axes": len(axis_rows), "axisRoots": len(root_rows),
               "unboundRoots": unbound, "system": system_code, "seconds": round(time.time() - t0, 1)}
    done = w.finish("fhirsmith-next tools/convert_icd11_editions.py", [source_info], summary)
    summary.update(done, seconds=round(time.time() - t0, 1))
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("source", type=Path, help="the WHO importer database (opened read-only)")
    parser.add_argument("dest", type=Path, help="directory for the edition files")
    parser.add_argument("--js", type=Path, required=True, help="FHIRsmith checkout with tx/importers/sqlite-v2")
    parser.add_argument("--systems", default="mms,icf,foundation")
    parser.add_argument("--suffix", default="", help="appended to each file name: icd11-mms-2026-01<suffix>.db")
    parser.add_argument(
        "--upstream-order",
        action="store_true",
        help="emit behaviour.expansionOrder='stored' and rank/ids orders matching upstream JS cs-icd11.js COALESCE(lft, id) order",
    )
    args = parser.parse_args()
    args.dest.mkdir(parents=True, exist_ok=True)
    info = {"name": args.source.name, "size": args.source.stat().st_size, "sha256": sha256(args.source)}
    with contextlib.closing(sqlite3.connect(args.source.resolve().as_uri() + "?mode=ro", uri=True)) as src:
        release = src.execute("SELECT value FROM meta WHERE key='release'").fetchone()[0]
        for code in args.systems.split(","):
            dest = args.dest / f"icd11-{code}-{release}{args.suffix}.db"
            print(
                json.dumps(
                    {"path": str(dest), **convert(src, code, dest, info, args.js, upstream_order=args.upstream_order)}
                ),
                flush=True,
            )


if __name__ == "__main__":
    main()
