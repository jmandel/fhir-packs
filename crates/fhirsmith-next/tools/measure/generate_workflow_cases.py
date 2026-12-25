#!/usr/bin/env python3
"""Generate source-derived synthetic discovery tasks, without querying a server.

Usage: python tools/measure/generate_workflow_cases.py --manifest MANIFEST --out SCRATCH
Writes development.json and held-out.json for the runner and provenance.json for audit.
The local source words and codes in these three outputs can be licensed content.
"""
import argparse
from collections import Counter
from contextlib import closing
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import random
import re
import sqlite3


# The pinned Round 0 inputs, as tx-terminology/1 files (same concept ids, codes and displays as the
# earlier v5 builds). The manifest locates the files; verify their bytes before opening them.
# Other installed editions never enter the sampling frame.
EDITIONS = {
    "snomed": (
        "http://snomed.info/sct", "http://snomed.info/sct/900000000000207008/version/20260701",
        "15dd259c85d06fad6ccfd17a47024aa018bd1623965cecdbb4947567ee103753",
    ),
    "loinc": (
        "http://loinc.org", "2.82",
        "16fb062e575b8c399cec4a9e6976f0696abb6db4ee2cbc2bc0f9fc1a316d18cf",
    ),
    "rxnorm": (
        "http://www.nlm.nih.gov/research/umls/rxnorm", "03022026",
        "c1030737b18b1da9dd355e923eb1e3c375226c67183effb69c7db547f69e587e",
    ),
}
SPLITS = ("development", "held-out")
STOP = set("and or of in by to on as with for from the at without a an other finding "
           "mg ml unit mass volume oral tablet injection unspecified presence specimen "
           "system method patient disorder level product solution".split())
TOKEN = re.compile(r"[a-z0-9]+(?:\.[0-9]+)*", re.ASCII)


@dataclass(frozen=True)
class Concept:
    ordinal: int
    code: str
    display: str

    def words(self):
        return TOKEN.findall(self.display.lower())


def digest(*parts):
    return hashlib.sha256("\0".join(map(str, parts)).encode()).digest()


def in_split(seed, system, code, split):
    return SPLITS[digest(seed, system, code)[0] % len(SPLITS)] == split


def eligible(db, name, concept):
    if len(concept.words()) < 2 or len(concept.display) > 130:
        return False
    if name == "loinc":
        # LOINC parts, survey answer strings and other ancillary concepts are outside this frame.
        return re.fullmatch(r"\d+-\d", concept.code) is not None
    if name == "rxnorm":
        # Require a non-suppressed atom and an ingredient or actual clinical/branded drug.
        rows = db.execute("""
            SELECT p.code, l.value FROM literal l JOIN property p ON p.id=l.property_id
            WHERE l.subject_id=? AND l.active=1 AND p.code IN ('SUPPRESS','TTY')
        """, (concept.ordinal,)).fetchall()
        return ("SUPPRESS", "N") in rows and any(
            p == "TTY" and v in {"IN", "PIN", "MIN", "SCD", "SBD"} for p, v in rows)
    return True


def nearby(db, name, target, anchor, seed, split, system, used):
    # The edition's trigram index only retrieves potential displays. Require the
    # literal whole word independently, so "hand" and "Chandler" cannot be neighbors.
    rows = db.execute("""
        SELECT c.id, c.code, c.display FROM ix_text_display s
        JOIN concept c ON c.id=s.rowid
        WHERE ix_text_display MATCH ? AND c.active=1 AND c.display IS NOT NULL
        ORDER BY s.rowid LIMIT 384
    """, ('"' + anchor + '"',))
    result = []
    for row in rows:
        c = Concept(*row)
        if (c.code == target.code or c.code in used or
                not in_split(seed, system, c.code, split) or anchor not in c.words()):
            continue
        if eligible(db, name, c):
            result.append(c)
    return result


def query(target, anchor, neighbors, word_budget, partial):
    # Choose tokens from the display by their distinguishing power among the
    # known neighboring displays. Targets are grounded independently of rank.
    terms = [anchor]
    candidates = [w for w in dict.fromkeys(target.words()) if w != anchor and w not in STOP]
    live = [c.words() for c in neighbors]
    while candidates and len(terms) < word_budget:
        def remaining(token):
            return sum(any(w.startswith(token) for w in words) for words in live)
        token = min(candidates, key=lambda w: (remaining(w), target.words().index(w)))
        terms.append(token)
        candidates.remove(token)
        live = [words for words in live if any(w.startswith(token) for w in words)]
    if len(terms) < 2:
        return None
    terms[1:] = sorted(terms[1:], key=target.words().index)
    if partial and terms[-1].isalpha() and len(terms[-1]) > 4:
        terms[-1] = terms[-1][:-1]
    final_matches = sum(all(any(w.startswith(t) for w in c.words()) for t in terms) for c in neighbors)
    if final_matches > len(neighbors) // 2:
        return None
    return terms, final_matches


def make_task(db, name, split, suite, slot, active_count, seed, used, prompts):
    system = EDITIONS[name][0]
    rng = random.Random(digest(seed, split, name, suite, slot))
    bounded = slot != (0 if suite == "ehr" else 1)
    desired = (16, 32, 24)[slot % 3]
    for _ in range(4000):
        row = db.execute("SELECT id,code,display FROM concept WHERE id=? "
                         "AND active=1 AND display IS NOT NULL", (rng.randint(1, active_count),)).fetchone()
        if not row:
            continue
        target = Concept(*row)
        if (target.code in used or not in_split(seed, system, target.code, split)
                or not eligible(db, name, target)):
            continue
        anchors = list(dict.fromkeys(w for w in target.words() if len(w) >= 4 and w not in STOP and w.isalpha()))
        rng.shuffle(anchors)
        for anchor in anchors:
            neighbors = nearby(db, name, target, anchor, seed, split, system, used)
            if len(neighbors) < 12:
                continue
            # Prefer near alternatives that share further words, breaking ties
            # with a stable seeded hash. Sorting removes query-order dependence.
            query_words = set(target.words()) - STOP
            neighbors.sort(key=lambda c: (-len(query_words.intersection(c.words())),
                                          digest(seed, target.code, c.code)))
            neighbors = neighbors[:desired]
            chosen = query(target, anchor, neighbors, 2 + slot % 3, suite == "ehr" and slot != 1)
            if chosen is None:
                continue
            terms, final_matches = chosen
            if " ".join(terms) in prompts:
                continue
            return assemble(name, split, suite, slot, bounded, rng, target, neighbors, terms, final_matches)
    raise ValueError(f"Insufficient eligible concepts for {name}/{split}/{suite}/{slot}")


def assemble(name, split, suite, slot, bounded, rng, target, neighbors, terms, final_matches):
    system, version, pin = EDITIONS[name]
    identifier = f"synthetic-{split}-{name}-{suite}-{slot + 1}"
    group = [target, *neighbors]
    rng.shuffle(group)
    include = {"system": system, "version": version}
    if bounded:
        include["concept"] = [{"code": c.code} for c in group]
    scope = {"resourceType": "ValueSet", "status": "active", "compose": {"include": [include]}}
    prefix = terms[0]
    final = " ".join(terms)
    if suite == "ehr":
        edits = list(dict.fromkeys([prefix[:1], prefix[:2], prefix[:4], prefix,
                                   prefix + " " + terms[1][:2], final]))
        steps = [{"op": "typeahead", "filters": edits, "interval_ms": 90, "count": 10,
                  "expect": {"target": True}}]
        intent = "Select the requested concept from a terminology picker"
    else:
        steps = [{"op": "expand", "filter": prefix, "count": 10},
                 {"op": "expand", "filter": final, "count": (10, 5, 20)[slot % 3],
                  "expect": {"target": True}}]
        intent = "Search, refine the query, then confirm the requested concept"
    steps.extend([{"op": "select"}, {"op": "lookup"}, {"op": "validate", "expect": {"result": True}}])
    task = {"id": identifier, "suite": suite, "kind": "workflow", "intent": f"{intent}: {target.display}",
            "source": f"Synthetic goal from {name} {version}, active concept {target.code}; indexed display neighbors",
            "scope": scope, "target": [system, target.code], "steps": steps}
    evidence = {"id": identifier, "split": split, "system": system, "version": version, "sha256": pin,
                "target": target.code, "display": target.display, "scope": "explicit-list" if bounded else "whole-edition",
                "anchor": prefix, "query": final, "witnesses_matching_final_prefixes": final_matches,
                "nearby": [{"code": c.code, "display": c.display} for c in neighbors]}
    return task, evidence


def generate(manifest_path, seed):
    manifest = json.loads(manifest_path.read_bytes())
    paths = {v.get("sha256"): (manifest_path.parent / v["path"]).resolve() for v in manifest["editions"]}
    tasks = {s: [] for s in SPLITS}
    witnesses = []
    for name, (system, version, pin) in EDITIONS.items():
        if pin not in paths:
            raise ValueError(f"Manifest omits pinned {name} {version}")
        path = paths[pin]
        with path.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != pin:
                raise ValueError(f"Source fingerprint mismatch for {path}")
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)) as db:
            uri, ver, active_count = db.execute("SELECT uri, version, active_count FROM code_system WHERE served=1").fetchone()
            if (uri, ver) != (system, version):
                raise ValueError(f"Edition metadata mismatch for {path}")
            used, prompts = set(), set()
            for split in SPLITS:
                for suite in ("ehr", "agent"):
                    for slot in range(3):
                        task, proof = make_task(db, name, split, suite, slot, active_count, seed, used, prompts)
                        prompts.add(proof["query"])
                        used.update([proof["target"], *(c["code"] for c in proof["nearby"])])
                        tasks[split].append(task)
                        witnesses.append(proof)
    check(tasks, witnesses, seed)
    return tasks, witnesses


def check(tasks, witnesses, seed):
    reserved = {s: set() for s in SPLITS}
    prompts = {s: set() for s in SPLITS}
    for entry in witnesses:
        split, system = entry["split"], entry["system"]
        codes = [entry["target"], *(c["code"] for c in entry["nearby"])]
        keys = {(system, code) for code in codes}
        if (len(codes) < 13 or len(keys) != len(codes) or reserved[split].intersection(keys)
                or not all(in_split(seed, system, c, split) for c in codes)):
            raise ValueError(f"Invalid split or reused source code in {entry['id']}")
        reserved[split].update(keys)
        prompts[split].add((system, entry["query"]))
    if reserved[SPLITS[0]].intersection(reserved[SPLITS[1]]) or prompts[SPLITS[0]].intersection(prompts[SPLITS[1]]):
        raise ValueError("Generated splits share source codes or final prompts")
    proofs = {entry["id"]: entry for entry in witnesses}
    for cases in tasks.values():
        for case in cases:
            proof = proofs[case["id"]]
            scope = case["scope"]["compose"]["include"][0]
            if case["target"] != [proof["system"], proof["target"]] or scope["version"] != proof["version"]:
                raise ValueError(f"Source target or scope mismatch in {case['id']}")
            if proof["scope"] == "explicit-list":
                expected = {proof["target"], *(c["code"] for c in proof["nearby"])}
                if {c["code"] for c in scope["concept"]} != expected:
                    raise ValueError(f"Listed scope mismatch in {case['id']}")
            elif "concept" in scope:
                raise ValueError(f"Unexpected restriction on whole-edition scope in {case['id']}")
        if len(cases) != 18 or set(Counter((c["target"][0], c["suite"]) for c in cases).values()) != {3}:
            raise ValueError("Unbalanced workflow sample")


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--manifest", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True, help="Local scratch output directory")
    ap.add_argument("--seed", default="interactive-workflows-v1")
    opts = ap.parse_args()
    tasks, evidence = generate(opts.manifest, opts.seed)
    opts.out.mkdir(parents=True, exist_ok=True)
    objects = {**tasks, "provenance": {"seed": opts.seed, "scenarios": evidence}}
    for name, obj in objects.items():
        (opts.out / f"{name}.json").write_text(json.dumps(obj, indent=2, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    main()
