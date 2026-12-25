#!/usr/bin/env python3
"""Convert FHIRsmith's OMOP database (omop_vYYYYMMDD.db) into one tx-terminology/1 file.

Reads the database read-only and writes <dest>/omop-<version>.db with what FHIRsmith's provider
(tx/cs/cs-omop.js) reports, as plain facts of the shared format:

- a concept per OMOP concept that cs-omop.js `locate` finds (its domain, concept class and
  vocabulary are in their tables), code = concept_id, display = concept_name, every concept
  active (`isInactive` is always false), ids in concept_id order;
- designations: the display (English, preferred), then each synonym in the language of its
  language concept (`#getSynonyms`: only those whose language concept is a concept of the file;
  English unless the concept is 'Spanish language');
- the `$lookup` literals of `extendLookup` / `#addExtendedProperties` (domain-id,
  concept-class-id, standard-concept ('NS' when none), vocabulary-id, concept-class-concept-id,
  domain-concept-id, valid-start-date, valid-end-date, vocabulary-concept-id, invalid-reason);
- `source-concept-code` as a `mapping` row to the concept's own vocabulary (when cs-omop.js
  `getUri` knows it), the row the implicit ConceptMaps `to-<vocabulary>` answer from;
- the relationships of `#addRelationships` as links: forward by relationship_id, then reverse
  by reverse_relationship_id where the other concept was not already a forward target.

What the file cannot say (the `domain` filter over standard concepts, the implicit value sets
and ConceptMaps, the refusals) is this server's OMOP rule (src/edition/omop.rs). Index tables
come from the JS index builder of the checkout given with --js (tools/tx_terminology.py).

    python3 -I tools/convert_omop_edition.py SOURCE DEST --js JS_CHECKOUT [--name omop-20240716.db]
"""
import argparse
import contextlib
import json
from pathlib import Path
import sqlite3
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from convert_icd11_editions import sha256  # noqa: E402
from tx_terminology import Writer  # noqa: E402

SYSTEM = "https://fhir-terminology.ohdsi.org"
# cs-omop.js getUri: the FHIR system of an OMOP vocabulary concept
VOCABULARY_URIS = {
    5046: "http://hl7.org/fhir/sid/icd-9-cm",
    44819097: "http://snomed.info/sct",
    44819098: "http://hl7.org/fhir/sid/icd-10-cm",
    44819099: "http://hl7.org/fhir/sid/icd-9-proc",
    44819100: "http://www.ama-assn.org/go/cpt",
    44819101: "http://terminology.hl7.org/CodeSystem/HCPCS-all-codes",
    44819102: "http://loinc.org",
    44819104: "http://www.nlm.nih.gov/research/umls/rxnorm",
    44819105: "http://hl7.org/fhir/sid/ndc",
    44819107: "http://unitsofmeasure.org",
    44819117: "http://www.whocc.no/atc",
    44819137: "http://nucc.org/provider-taxonomy",
}
# the literal properties, in the order extendLookup reports them (source-concept-code, a mapping
# row, comes between valid-end-date and vocabulary-concept-id); filterable: what the `domain`
# filter reads
LITERALS = [("domain-id", "code"), ("concept-class-id", "code"), ("standard-concept", "code"),
            ("vocabulary-id", "string"), ("concept-class-concept-id", "code"), ("domain-concept-id", "code"),
            ("valid-start-date", "date"), ("valid-end-date", "date"), ("vocabulary-concept-id", "code"),
            ("invalid-reason", "string")]
FILTERED = {"domain-id", "standard-concept"}


def lang(name):
    """cs-omop.js getLang"""
    return "es" if name == "Spanish language" else "en"


def date(value):
    """cs-omop.js #addDateProperty: YYYYMMDD as YYYY-MM-DD"""
    v = str(value)
    return f"{v[:4]}-{v[4:6]}-{v[6:8]}" if len(v) == 8 and "-" not in v else v


def version_of(src):
    """cs-omop.js #loadVersion: the last word of the OMOP Extension vocabulary's version"""
    row = src.execute("SELECT vocabulary_version FROM Vocabularies WHERE vocabulary_id = 'OMOP Extension'").fetchone()
    if not row or row[0] is None:
        return "unknown"
    return row[0].rsplit(" ", 1)[-1]


def convert(src, dest, source_info, js):
    t0 = time.time()
    version = version_of(src)
    concepts = src.execute(
        "SELECT c.concept_id, c.concept_name, c.standard_concept, d.domain_id, cc.concept_class_id, v.vocabulary_id, "
        "c.concept_class_id, c.domain_id, c.valid_start_date, c.valid_end_date, c.concept_code, c.vocabulary_id, "
        "c.invalid_reason, c.rowid FROM Concepts c, Domains d, ConceptClasses cc, Vocabularies v "
        "WHERE c.domain_id = d.domain_concept_id AND cc.concept_class_concept_id = c.concept_class_id "
        "AND c.vocabulary_id = v.vocabulary_concept_id ORDER BY c.concept_id").fetchall()
    cid = {row[0]: i + 1 for i, row in enumerate(concepts)}
    n = len(concepts)
    names = {row[0]: row[1] for row in src.execute("SELECT concept_id, concept_name FROM Concepts")}

    w = Writer(dest, js)
    db = w.db
    # FHIRsmith lists and reads the provider as CodeSystem/x-omop (cs-omop.js id())
    resource = {"resourceType": "CodeSystem", "id": "x-omop", "url": SYSTEM, "version": version,
                "name": "OMOP_Concepts", "title": "OMOP Unified Vocabularies", "status": "active",
                "content": "complete"}
    db.execute("INSERT INTO code_system (cs_id,uri,version,name,title,description,release_date,content,case_sensitive,"
               "default_language,served,concept_count,active_count,resource) "
               "VALUES (1,?,?,?,?,?,NULL,'complete',1,'en',1,?,?,?)",
               (SYSTEM, version, "OMOP_Concepts", "OMOP Unified Vocabularies", f"OMOP Concepts, release {version}",
                n, n, json.dumps(resource)))
    w.behaviour("preferredForLanguage", True)
    w.behaviour("lookupName", "title")
    w.behaviour("versionAlgorithm", "date")
    w.behaviour("expansionOrder", "stored")

    pid = {}
    for code, fhir_type in LITERALS:
        pid[code] = w.property(code, "literal", fhir_type=fhir_type, filterable=1 if code in FILTERED else 0)
    pid["source-concept-code"] = w.property("source-concept-code", "literal", fhir_type="Coding", filterable=0)

    concept_rows, item_rows, literal_rows, mapping_rows = [], [], [], []
    synonyms = {}
    for concept_id, text, language in src.execute(
            "SELECT s.concept_id, s.concept_synonym_name, l.concept_name FROM ConceptSynonyms s, Concepts l "
            "WHERE s.language_concept_id = l.concept_id ORDER BY s.rowid"):
        if concept_id in cid and text:
            synonyms.setdefault(concept_id, []).append((text, lang(language)))
    for (concept_id, name, standard, domain, concept_class, vocabulary, class_key, domain_key, start, end,
         source_code, vocabulary_key, invalid, _rowid) in concepts:
        c = cid[concept_id]
        concept_rows.append((c, str(concept_id), 1, name or ""))
        if name:
            item_rows.append((c, "en", name, 1))
        for text, language in synonyms.get(concept_id, []):
            item_rows.append((c, language, text, 0))
        values = {"domain-id": domain, "concept-class-id": concept_class, "standard-concept": standard or "NS",
                  "vocabulary-id": vocabulary, "concept-class-concept-id": class_key,
                  "domain-concept-id": domain_key, "valid-start-date": date(start) if start else None,
                  "valid-end-date": date(end) if end else None, "vocabulary-concept-id": vocabulary_key,
                  "invalid-reason": invalid or None}
        for code, _ in LITERALS:
            if values[code] is not None:
                literal_rows.append((c, pid[code], 0, str(values[code]), 1))
        uri = VOCABULARY_URIS.get(vocabulary_key)
        if source_code and uri:
            mapping_rows.append((c, pid["source-concept-code"], uri, None, source_code, None, "equivalent"))

    # relationships (cs-omop.js #addRelationships): the concepts' own names, in its query order
    rel_names = {}
    for key, forward, reverse in src.execute(
            "SELECT relationship_concept_id, relationship_id, reverse_relationship_id FROM Relationships"):
        rel_names[key] = (forward, reverse)
    rels = src.execute("SELECT concept_id_1, concept_id_2, relationship_id FROM ConceptRelationships ORDER BY rowid").fetchall()
    links = {}  # subject -> [(property code, target)]
    forward_targets = {}
    for a, b, key in rels:
        if a in cid and b in cid and key in rel_names and rel_names[key][0]:
            links.setdefault(a, []).append((rel_names[key][0], b))
            forward_targets.setdefault(a, set()).add(b)
    for a, b, key in rels:
        if a in cid and b in cid and key in rel_names and rel_names[key][1] and a not in forward_targets.get(b, ()):
            links.setdefault(b, []).append((rel_names[key][1], a))
    link_pid = {}
    for subject in sorted(links):
        for code, _ in links[subject]:
            if code not in link_pid:
                link_pid[code] = None
    for code in sorted(link_pid):
        link_pid[code] = w.property(code, "link", filterable=0)
    link_rows = []
    for subject, targets in links.items():
        seen = set()
        for seq, (code, target) in enumerate(targets):
            if (code, target) in seen:
                continue
            seen.add((code, target))
            link_rows.append((cid[subject], link_pid[code], 0, cid[target], 1, seq))

    concept_rows.sort()
    db.executemany("INSERT INTO concept VALUES (?,1,?,?,?)", concept_rows)
    db.executemany("INSERT INTO item (id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) "
                   "VALUES (?,?,0,NULL,1,?,NULL,?,1,?,NULL)",
                   [(n + 1 + i, c, language, text, preferred) for i, (c, language, text, preferred) in enumerate(item_rows)])
    literal_rows.sort()
    db.executemany("INSERT INTO literal VALUES (?,?,?,?,?)", literal_rows)
    db.executemany("INSERT INTO mapping VALUES (?,?,?,?,?,?,?)", sorted(mapping_rows))
    db.executemany("INSERT INTO link VALUES (?,?,?,?,?,?)", sorted(link_rows))
    w.order("walk", list(range(1, n + 1)), reached=n)
    # the stored order: cs-omop.js lists a domain selection from `Concepts` with no ORDER BY, so in
    # source `Concepts.rowid` order
    rowid_order = [cid[row[0]] for row in sorted(concepts, key=lambda r: r[-1])]
    rank = [0] * (n + 1)
    for pos, c in enumerate(rowid_order):
        rank[c] = pos
    w.order("ids", rowid_order + [0])
    w.order("rank", rank)
    summary = {"concepts": n, "designations": len(item_rows), "literals": len(literal_rows),
               "mappings": len(mapping_rows), "links": len(link_rows), "relationships": len(link_pid),
               "skippedConcepts": len(names) - n}
    done = w.finish("fhirsmith-next tools/convert_omop_edition.py", [source_info], summary)
    summary.update(done, seconds=round(time.time() - t0, 1))
    return version, summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="the FHIRsmith OMOP database (opened read-only)")
    parser.add_argument("dest", type=Path, help="directory for the edition file")
    parser.add_argument("--name", help="file name of the edition (default omop-<version>.db)")
    parser.add_argument("--js", type=Path, required=True, help="FHIRsmith checkout with tx/importers/sqlite-v2")
    args = parser.parse_args()
    args.dest.mkdir(parents=True, exist_ok=True)
    info = {"name": args.source.name, "size": args.source.stat().st_size, "sha256": sha256(args.source)}
    uri = args.source.resolve().as_uri() + "?mode=ro&immutable=1"
    with contextlib.closing(sqlite3.connect(uri, uri=True)) as src:
        dest = args.dest / (args.name or f"omop-{version_of(src)}.db")
        version, summary = convert(src, dest, info, args.js)
    print(json.dumps({"path": str(dest), "version": version, **summary}), flush=True)


if __name__ == "__main__":
    main()
