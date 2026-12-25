#!/usr/bin/env python3
"""Convert FHIRsmith's NDC database (ndc-YYYYMMDD.db) into one tx-terminology/1 file.

Reads the importer database read-only and writes <dest>/ndc-<version>.db. The behaviour of
FHIRsmith's provider (tx/cs/cs-ndc.js) is file data: the catalog and meta behaviour.* keys (see
docs/edition-providers.md, NDC). The index tables are built by the JS index builder of the checkout
given with --js (tools/tx_terminology.py).

    python3 -I tools/convert_ndc_edition.py SOURCE DEST --js JS_CHECKOUT [--name ndc-20261117-t1.db]
"""
import argparse
import contextlib
import json
from pathlib import Path
import re
import sqlite3
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from convert_icd11_editions import sha256  # noqa: E402
from tx_terminology import Writer, id_value  # noqa: E402

SYSTEM = "http://hl7.org/fhir/sid/ndc"
# cs-ndc.js NDC_CODE11_PREFERENCE: the package an 11 digit code shared by two packages means
CODE11_PREFERENCE = "Active DESC, LastSeen DESC, NDCKey"
# the properties cs-ndc.js extendLookup reports, before the FDA ones (NDCProperties)
CORE = ["code-type", "description", "synonym", "product", "type", "active", "trade-name", "dose-form", "route",
        "company", "category", "generic"]
# filter-only property: whether a code is a product or a package (cs-ndc.js filter `kind`)
KIND = "kind"
# the properties cs-ndc.js filters on (filterable; `inactive` is the concept's status)
FILTERED = ["kind", "category", "code-type"]
# cs-ndc.js #filterSpec: the only filters it understands (any other is FILTER_NOT_UNDERSTOOD),
# as behaviour.filters
FILTERS = [
    {"code": "inactive", "operator": ["="], "values": ["true", "false"]},
    {"code": "kind", "operator": ["="], "values": ["product", "package"]},
    {"code": "category", "operator": ["=", "in"]},
    {"code": "code-type", "operator": ["="], "values": ["10-digit", "11-digit", "product"]},
]


def version_name(version):
    """cs-ndc.js ndcVersionName: YYYY-MM-DD is reported as YYYYMMDD."""
    s = str(version)
    return s.replace("-", "") if re.fullmatch(r"\d{4}-\d{2}-\d{2}", s) else s


def product_display(trade, suffix):
    trade, suffix = trade or "", suffix or ""
    return (f"{trade} {suffix} (product)" if suffix else f"{trade} (product)").strip()


def package_display(trade, suffix, description):
    display = trade or ""
    if suffix:
        display += f" {suffix}"
    if description:
        display += f", {description}"
    display += " (package)"
    return re.sub(r"\s+", " ", display).strip()


def convert(src, dest, source_info, js):
    t0 = time.time()
    (raw_version,) = src.execute("SELECT Version FROM NDCVersion ORDER BY Version DESC LIMIT 1").fetchone()
    version = version_name(raw_version)
    names = {}
    for key, table in (("type", "NDCProductTypes"), ("company", "NDCOrganizations"), ("dose-form", "NDCDoseForms"),
                       ("route", "NDCRoutes")):
        names[key] = dict(src.execute(f"SELECT NDCKey, Name FROM {table}"))
    products = src.execute("SELECT NDCKey, Code, Active, Type, TradeName, Suffix, DoseForm, Route, Company, Category, "
                           "Generics FROM NDCProducts ORDER BY NDCKey").fetchall()
    packages = src.execute("SELECT NDCKey, ProductKey, Code, Code11, Active, Description FROM NDCPackages "
                           "ORDER BY NDCKey").fetchall()
    # the package each 11 digit code means
    owner = {}
    for key, code11 in src.execute(f"SELECT NDCKey, Code11 FROM NDCPackages ORDER BY {CODE11_PREFERENCE}"):
        owner.setdefault(code11, key)
    by_product = {p[0]: p for p in products}

    # FHIRsmith lists a selection as products, then packages, each in NDCKey order. Concept ids
    # put the active concepts first (the format's rule); ix_order keeps FHIRsmith's order.
    listing = [("p", p[0]) for p in products] + [("k", k[0]) for k in packages]
    active = {("p", p[0]) for p in products if p[2] == 1} | {("k", k[0]) for k in packages if k[4] == 1}
    numbered = [x for x in listing if x in active] + [x for x in listing if x not in active]
    cid = {x: i + 1 for i, x in enumerate(numbered)}
    n = len(numbered)
    n_active = len(active)

    w = Writer(dest, js)
    db = w.db
    # FHIRsmith lists and reads the NDC provider as CodeSystem/x-ndc (cs-ndc.js id())
    resource = {"resourceType": "CodeSystem", "id": "x-ndc", "url": SYSTEM, "version": version, "status": "active",
                "content": "complete"}
    db.execute("INSERT INTO code_system (cs_id,uri,version,name,title,description,release_date,content,case_sensitive,"
               "default_language,served,concept_count,active_count,resource) "
               "VALUES (1,?,?,?,?,?,?,'complete',1,'en',1,?,?,?)",
               (SYSTEM, version, "NDC Codes", "National Drug Code (NDC) Directory",
                "National Drug Code (NDC) Directory", str(raw_version), n, n_active, json.dumps(resource)))
    w.behaviour("preferredForLanguage", True)
    # an 11 digit code is a code of its own (cs-ndc.js locate), read with these values
    w.behaviour("aliasLiterals", {"code-type": "11-digit", "synonym": "{code}"})
    w.behaviour("expansionOrder", "stored")
    w.behaviour("filters", FILTERS)

    extra_names = [r[0] for r in src.execute("SELECT Name FROM NDCProperties GROUP BY Name ORDER BY min(rowid)")]
    pid = {}
    for code in CORE + [KIND] + [x for x in extra_names if x not in CORE and x != KIND]:
        pid[code] = w.property(code, "literal", fhir_type="string", filterable=1 if code in FILTERED else 0,
                               report="named" if code == KIND else None)
    code11_scheme = w.property("code11", "identifier", filterable=0)

    extras = {}  # (IsPackage, NDCKey) -> [(Name, Value)] in rowid order
    for key, is_package, name, value in src.execute(
            "SELECT NDCKey, IsPackage, Name, Value FROM NDCProperties ORDER BY rowid"):
        extras.setdefault((is_package, key), []).append((name, value))

    concept_rows, item_rows, literal_rows, identifier_rows = [], [], [], []

    def literals(c, props):
        """props: (name, value) in report order. Empty values are not reported (cs-ndc.js
        #addProperty). seq numbers a concept's values of one property in report order (the
        source's rowid order, which order.literals `stored` lists); a repeated value is kept, its
        copies apart by group (the primary key)."""
        seq, copies = {}, {}
        for name, value in props:
            if value is None or value == "":
                continue
            value = str(value)
            seq[name] = seq.get(name, -1) + 1
            copies[(name, value)] = copies.get((name, value), -1) + 1
            literal_rows.append((c, pid[name], copies[(name, value)], value, 1, seq[name]))

    def common(product, is_active):
        _, _, _, type_, trade, _, dose, route, company, category, generics = product
        return [("type", names["type"].get(type_)), ("active", "true" if is_active else "false"),
                ("trade-name", trade), ("dose-form", names["dose-form"].get(dose)),
                ("route", names["route"].get(route)), ("company", names["company"].get(company)),
                ("category", category), ("generic", generics)]

    for p in products:
        key, code, is_active = p[0], p[1], p[2] == 1
        c = cid[("p", key)]
        display = product_display(p[4], p[5])
        concept_rows.append((c, code, 1 if is_active else 0, display))
        item_rows.append((c, display.strip()))
        literals(c, [("code-type", "product"), ("description", display)] + common(p, is_active)
                 + [(KIND, "product")] + extras.get((0, key), []))
    for k in packages:
        key, product_key, code, code11, is_active, description = k[0], k[1], k[2], k[3], k[4] == 1, k[5]
        p = by_product[product_key]
        c = cid[("k", key)]
        display = package_display(p[4], p[5], description)
        concept_rows.append((c, code, 1 if is_active else 0, display))
        item_rows.append((c, display.strip()))
        owns = owner.get(code11) == key
        own = extras.get((1, key), [])
        own_names = {name for name, _ in own}
        inherited = [(name, value) for name, value in extras.get((0, product_key), []) if name not in own_names]
        literals(c, [("code-type", "10-digit"), ("synonym", code11 if owns else None), ("description", display),
                     ("product", p[1])] + common(p, is_active) + [(KIND, "package")] + own + inherited)
        if code11 and code11 != code:
            # the package a shared 11 digit code means answers it (resolves 2); the other keeps it
            # as a fact only (resolves 0)
            identifier_rows.append((code11_scheme, id_value(code11), c, 2 if owns else 0))

    concept_rows.sort()
    item_rows.sort()
    db.executemany("INSERT INTO concept VALUES (?,1,?,?,?)", concept_rows)
    db.executemany("INSERT INTO item (id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) "
                   "VALUES (?,?,0,NULL,1,'en',NULL,?,1,1,NULL)",
                   [(n + 1 + i, c, t) for i, (c, t) in enumerate(item_rows)])
    literal_rows.sort()
    db.executemany("INSERT INTO literal (subject_id,property_id,group_id,value,active,seq) VALUES (?,?,?,?,?,?)", literal_rows)
    db.executemany("INSERT INTO identifier VALUES (?,?,?,?)", sorted(identifier_rows, key=lambda r: (r[0], isinstance(r[1], str), r[1], r[2])))

    # FHIRsmith's listing order (derived by this converter): walk = the listing, rank[id] = place,
    # ids[place] = id (rank and ids of length N+1, as the JS order builder writes them)
    walk = [cid[x] for x in listing]
    rank = [0] * (n + 1)
    for position, c in enumerate(walk):
        rank[c] = position
    w.order("walk", walk, reached=n)
    w.order("rank", rank)
    w.order("ids", walk + [0])
    summary = {"concepts": n, "activeConcepts": n_active, "products": len(products), "packages": len(packages),
               "literals": len(literal_rows), "identifiers": len(identifier_rows),
               "answeredIdentifiers": sum(1 for r in identifier_rows if r[3] == 2)}
    done = w.finish("fhirsmith-next tools/convert_ndc_edition.py", [source_info], summary)
    summary.update(done, seconds=round(time.time() - t0, 1))
    return version, summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="the FHIRsmith NDC database (opened read-only)")
    parser.add_argument("dest", type=Path, help="directory for the edition file")
    parser.add_argument("--name", help="file name of the edition (default ndc-<version>.db)")
    parser.add_argument("--js", type=Path, required=True, help="FHIRsmith checkout with tx/importers/sqlite-v2")
    args = parser.parse_args()
    args.dest.mkdir(parents=True, exist_ok=True)
    info = {"name": args.source.name, "size": args.source.stat().st_size, "sha256": sha256(args.source)}
    uri = args.source.resolve().as_uri() + "?mode=ro&immutable=1"
    with contextlib.closing(sqlite3.connect(uri, uri=True)) as src:
        (raw,) = src.execute("SELECT Version FROM NDCVersion ORDER BY Version DESC LIMIT 1").fetchone()
        dest = args.dest / (args.name or f"ndc-{version_name(raw)}.db")
        version, summary = convert(src, dest, info, args.js)
    print(json.dumps({"path": str(dest), "version": version, **summary}), flush=True)


if __name__ == "__main__":
    main()
