#!/usr/bin/env python3
"""Seeded, non-repeating request pools for the 20 tx-benchmark Round 0 cases.

Inputs are drawn from the terminology a server manifest installs (edition
SQLite files and FHIR packages), not from the published pools.  The output is
a k6 `pools/` tree with the same file names and entry shapes as the upstream
benchmark, so the unmodified upstream case scripts load it.

Every pool is sized so that the number of distinct requests it produces is at
least ten times the capacity of any answer-reuse layer that could serve the
case, wherever the installed content has that many distinct inputs.  The
achieved numbers are written to POOLS.json next to the pools.

    generate_workload.py --manifest M.json --seed 1 --out DIR

The same seed and the same installed content give the same bytes.
"""
import argparse
import collections
import hashlib
import json
import random
import re
import sqlite3
import sys
from pathlib import Path

SNOMED = "http://snomed.info/sct"
LOINC = "http://loinc.org"
RXNORM = "http://www.nlm.nih.gov/research/umls/rxnorm"
INTERNATIONAL = "900000000000207008"

# Capacities of the answer-reuse layers of fhirsmith-next (src/reuse.rs).
RESPONSE_KEYS = 16 * 512          # encoded response bodies
RANKED_TEXT_LISTS = 2048          # ranked text lists per edition
LISTED_VALUE_SETS = 128           # installed ValueSet ordinal lists
FILTER_SETS = 128                 # shared native filter sets
TIMES = 10

WORD = re.compile(r"[a-z0-9]+")


def rng(seed, name):
    return random.Random(f"{seed}:{name}")


def weighted(r, table):
    values, weights = zip(*table)
    return r.choices(values, weights)[0]


def open_db(path):
    return sqlite3.connect(f"file:{path}?mode=ro&immutable=1", uri=True)


def words_of(text):
    return [w for w in WORD.findall(text.lower()) if len(w) > 1]


class Snomed:
    def __init__(self, path):
        db = open_db(path)
        cs, self.version = db.execute("select cs_id, version from code_system where served = 1").fetchone()
        self.code, self.display, self.active = {}, {}, []
        for cid, code, active, display in db.execute(
            "select id, code, active, display from concept order by id"
        ):
            self.code[cid] = code
            if active:
                self.active.append(cid)
                self.display[cid] = display or ""
        active = set(self.active)
        isa = [r[0] for r in db.execute("select id from property where cs_id = ? and subsumption = 1", (cs,))]
        marks = ",".join(map(str, isa))
        self.parents = collections.defaultdict(list)
        self.children = collections.defaultdict(list)
        for child, parent in db.execute(
            f"select subject_id, target_id from link where active = 1 and property_id in ({marks}) order by 1, 2"
        ):
            if child in active and parent in active:
                self.parents[child].append(parent)
                self.children[parent].append(child)
        attributes = {
            pid: code
            for pid, code in db.execute(
                "select id, code from property where cs_id = ? and subsumption = 0 and shape in ('link', 'both')", (cs,))
            if code.isdigit()
        }
        marks = ",".join(map(str, sorted(attributes)))
        self.attributes = collections.defaultdict(list)   # concept -> [(attribute code, value concept)]
        for source, pid, target in db.execute(
            f"select distinct subject_id, property_id, target_id from link "
            f"where active = 1 and property_id in ({marks}) order by 1, 2, 3"
        ):
            if source in active and target in active:
                self.attributes[source].append((attributes[pid], target))
        self.with_attributes = sorted(self.attributes)
        self.replaced = [
            code for (code,) in db.execute(
                "select c.code from record m join concept c on c.id = m.subject_id "
                "where m.relation_id = (select id from property where cs_id = ? and code = '900000000000526001') "
                "group by c.code order by c.id", (cs,)
            )
        ]
        self.terms = [
            term for (term,) in db.execute(
                "select d.text from item d join concept c on c.id = d.concept_id "
                "where (d.kind = 0 or d.use_id is not null) and d.active = 1 and c.active = 1 order by d.id"
            )
        ]
        self._ancestors = {}

    def ancestors(self, cid):
        """Proper ancestors, sorted."""
        found = self._ancestors.get(cid)
        if found is None:
            seen, stack = set(), list(self.parents.get(cid, ()))
            while stack:
                node = stack.pop()
                if node not in seen:
                    seen.add(node)
                    stack.extend(self.parents.get(node, ()))
            found = self._ancestors[cid] = sorted(seen)
        return found

    def size(self, cid, cap):
        """Number of descendants including the concept, counted up to cap."""
        seen, stack = {cid}, [cid]
        while stack and len(seen) < cap:
            for child in self.children.get(stack.pop(), ()):
                if child not in seen:
                    seen.add(child)
                    stack.append(child)
        return len(seen)

    def root_of(self, r, cid, proper=False):
        """A random ancestor of a concept: roots of every size occur, large and small."""
        up = self.ancestors(cid)
        if not up:
            return cid
        if not proper and r.random() < 0.1:
            return cid
        return r.choice(up)


class Vocabulary:
    """Words of installed display terms, with the number of terms each occurs in."""

    def __init__(self, terms):
        self.terms = terms
        counts = collections.Counter()
        for term in terms:
            counts.update(set(words_of(term)))
        self.words = sorted(counts)
        self.weights = [counts[w] for w in self.words]
        self.counts = counts

    def rare(self, r):
        return r.choice(self.words)

    def broad(self, r):
        return r.choices(self.words, self.weights)[0]

    def phrase(self, r, n):
        for _ in range(200):
            words = words_of(r.choice(self.terms))
            if len(words) >= n:
                start = r.randrange(len(words) - n + 1)
                return " ".join(words[start:start + n])
        return self.broad(r)

    def text(self, r, mix):
        kind = weighted(r, mix)
        if kind == "rare":
            return self.rare(r)
        if kind == "broad":
            return self.broad(r)
        if kind == "prefix":
            word = self.broad(r)
            return word[: r.randint(1, min(5, len(word)))]
        return self.phrase(r, 2 if kind == "two" else 3)


def distinct(make, wanted, limit=None):
    """Calls make() until `wanted` distinct entries exist; order of first draw is kept."""
    seen, out, tries = set(), [], 0
    limit = limit or wanted * 40
    while len(out) < wanted and tries < limit:
        tries += 1
        entry = make()
        if entry is None:
            continue
        key = json.dumps(entry, sort_keys=True)
        if key not in seen:
            seen.add(key)
            out.append(entry)
    return out


def package_resources(directories):
    """Package resources by type, in manifest order then file name."""
    found = collections.defaultdict(list)
    for directory in directories:
        root = Path(directory) / "package"
        for path in sorted(root.glob("*.json")):
            if path.name in ("package.json", ".index.json"):
                continue
            try:
                resource = json.loads(path.read_text())
            except (ValueError, UnicodeDecodeError):
                continue
            kind = resource.get("resourceType")
            if kind in ("CodeSystem", "ValueSet", "ConceptMap"):
                found[kind].append(resource)
    return found


def nested_codes(concepts):
    for concept in concepts or ():
        if "code" in concept:
            yield concept["code"]
        yield from nested_codes(concept.get("concept"))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--manifest", required=True)
    parser.add_argument("--seed", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--label", default="non-repeating")
    args = parser.parse_args()
    seed = args.seed
    manifest_path = Path(args.manifest)
    manifest = json.loads(manifest_path.read_text())
    out = Path(args.out)
    if out.exists() and any(out.iterdir()):
        sys.exit(f"{out} is not empty; pools are written once and never overwritten")

    sct = loinc_db = rx_db = None
    editions = {}
    for edition in manifest["editions"]:
        db = open_db(edition["path"])
        uri, version = db.execute("select uri, version from code_system where served = 1").fetchone()
        module = db.execute("select value from meta where key = 'edition'").fetchone()
        module = module and module[0]
        editions[edition["path"]] = {"uri": uri, "version": version}
        if uri == SNOMED and module == INTERNATIONAL:
            sct = Snomed(edition["path"])
        elif uri == LOINC:
            loinc_db = db
        elif uri == RXNORM:
            rx_db = db
    if not (sct and loinc_db and rx_db):
        sys.exit("the manifest must install SNOMED CT International, LOINC and RxNorm")
    packages = package_resources(manifest["resources"])
    pools, notes = {}, {}

    def put(name, entries, case, needed, reason, requests=None):
        pools[name] = entries
        requests = requests if requests is not None else len(entries)
        notes.setdefault(name, []).append({
            "case": case, "entries": len(entries), "distinct_requests": requests,
            "needed_for_10x": needed, "meets_10x": requests >= needed, "sizing": reason,
        })

    # ── Point lookups and validation: random existing active codes ──────────
    need = RESPONSE_KEYS * TIMES
    r = rng(seed, "snomed-codes")
    codes = r.sample(sct.active, 100_000)
    put("snomed/codes.json", [sct.code[c] for c in codes], "LK01", need,
        "response layer holds 8,192 URLs")
    notes["snomed/codes.json"].append({"case": "VC01", "entries": 100_000, "distinct_requests": 100_000,
                                       "needed_for_10x": 0, "meets_10x": True, "sizing": "no answer reuse applies"})
    r = rng(seed, "snomed-code-display")
    put("snomed/code-display.json", [[sct.code[c], sct.display[c]] for c in r.sample(sct.active, 100_000)],
        "VC02", 0, "no answer reuse applies")
    r = rng(seed, "snomed-nonexistent")
    known = set(sct.code.values())
    put("snomed/codes-nonexistent.json",
        distinct(lambda: (lambda c: None if c in known else c)("9999" + sct.code[r.choice(sct.active)]), 100_000),
        "LK05", 0, "not-found answers are not stored")

    loinc_codes = [c for (c,) in loinc_db.execute("select code from concept where active = 1 order by id")]
    put("loinc/codes.json", rng(seed, "loinc-codes").sample(loinc_codes, 100_000), "LK02", need,
        "response layer holds 8,192 URLs")
    rx_codes = [c for (c,) in rx_db.execute("select code from concept where active = 1 order by id")]
    put("rxnorm/codes.json", rng(seed, "rxnorm-codes").sample(rx_codes, 100_000), "LK04", need,
        "response layer holds 8,192 URLs")

    native = {e["uri"] for e in editions.values()}
    tuples, seen = [], set()
    for system in packages["CodeSystem"]:
        if system.get("content") != "complete" or system.get("url") in native or not system.get("version"):
            continue
        for code in nested_codes(system.get("concept")):
            key = (system["url"], code, system["version"])
            if key not in seen:
                seen.add(key)
                tuples.append(list(key))
    r = rng(seed, "package-tuples")
    r.shuffle(tuples)
    put("fhir-pkg/tuples.json", tuples[:100_000], "LK03", need, "response layer holds 8,192 URLs")

    # ── Hierarchy membership and subsumption ────────────────────────────────
    r = rng(seed, "isa-entries")

    def isa_entry():
        code = r.choice(sct.active)
        if r.random() < 0.8:
            root = sct.root_of(r, code)
        else:  # a root taken from an unrelated concept; usually not an ancestor
            root = sct.root_of(r, r.choice(sct.active))
        return {"valueSetUrl": f"{SNOMED}?fhir_vs=isa/{sct.code[root]}", "code": sct.code[code]}

    put("snomed/isa-entries.json", distinct(isa_entry, 50_000), "VC03", 0, "no answer reuse applies")

    r = rng(seed, "subsumes")

    def subsumes_entry():
        kind = weighted(r, [("subsumes", 300), ("subsumed-by", 300), ("not-subsumed", 125), ("equivalent", 50)])
        a = r.choice(sct.active)
        if kind == "equivalent":
            return {"codeA": sct.code[a], "codeB": sct.code[a], "expected": kind}
        if kind == "not-subsumed":
            b = r.choice(sct.active)
            if a == b or a in sct.ancestors(b) or b in sct.ancestors(a):
                return None
            return {"codeA": sct.code[a], "codeB": sct.code[b], "expected": kind}
        up = sct.ancestors(a)
        if not up:
            return None
        b = r.choice(up)
        pair = (b, a) if kind == "subsumes" else (a, b)
        return {"codeA": sct.code[pair[0]], "codeB": sct.code[pair[1]], "expected": kind}

    put("subsumes/snomed-subsumes.json", distinct(subsumes_entry, 50_000), "SS01", 0, "no answer reuse applies")

    # ── Translation ─────────────────────────────────────────────────────────
    r = rng(seed, "replaced-by")
    replaced = r.sample(sct.replaced, min(20_000, len(sct.replaced)))
    put("conceptmap/snomed-replacedby.json",
        [{"url": f"{SNOMED}?fhir_cm=900000000000526001", "code": c} for c in replaced],
        "CM01", 0, "no answer reuse applies")
    maps, seen = [], set()
    for concept_map in packages["ConceptMap"]:
        url = concept_map.get("url")
        for group in concept_map.get("group", ()):
            if not (url and group.get("source") and group.get("target")):
                continue
            for element in group.get("element", ()):
                targets = [t for t in element.get("target", ()) if t.get("code")
                           and t.get("equivalence") not in ("unmatched", "disjoint")]
                key = (url, group["source"], element.get("code"), group["target"])
                if targets and element.get("code") and key not in seen:
                    seen.add(key)
                    maps.append(dict(zip(("url", "system", "code", "target"), key)))
    rng(seed, "package-maps").shuffle(maps)
    put("conceptmap/cm-packages.json", maps, "CM02", 0,
        "no answer reuse applies; every mapped source code of every installed package ConceptMap")

    # ── Resource search ─────────────────────────────────────────────────────
    r = rng(seed, "search")
    value_set_urls = sorted({v["url"] for v in packages["ValueSet"] if v.get("url")})
    code_systems = sorted({(c["url"], c.get("version")) for c in packages["CodeSystem"] if c.get("url")},
                          key=lambda p: (p[0], p[1] or ""))

    def search_entry():
        kind = weighted(r, [("vs-url", 800), ("cs-url-version", 500), ("cs-page", 200), ("vs-page", 200), ("cs-url", 100)])
        if kind == "vs-url":
            return {"resourceType": "ValueSet", "params": {"url": r.choice(value_set_urls), "_count": r.randint(1, 50)}}
        if kind == "cs-url-version":
            url, version = r.choice(code_systems)
            return {"resourceType": "CodeSystem", "params": {"url": url, "version": version}} if version else None
        if kind == "cs-url":
            return {"resourceType": "CodeSystem", "params": {"url": r.choice(code_systems)[0]}}
        return {"resourceType": "CodeSystem" if kind == "cs-page" else "ValueSet",
                "params": {"_count": r.randint(1, 200), "_summary": "true"}}

    put("fhir-search/requests.json", distinct(search_entry, 100_000, limit=3_000_000), "FS01", need,
        "response layer holds 8,192 URLs; the page size varies so that distinct URLs exist")

    # ── SNOMED hierarchy pages ──────────────────────────────────────────────
    r = rng(seed, "expand-pages")
    counts = [(1, 620), (10, 620), (100, 594), (200, 580), (300, 580), (400, 580), (500, 580),
              (600, 480), (700, 480), (800, 480), (900, 480), (1000, 480), (50, 22)]

    def page_entry():
        root = sct.root_of(r, r.choice(sct.active))
        size = sct.size(root, 600)
        offsets = [o for o in (0, 10, 50, 100, 200, 300, 400, 500) if o < size]
        return {"concept": sct.code[root], "count": weighted(r, counts), "offset": r.choice(offsets)}

    put("snomed/snomed-expand.json", distinct(page_entry, 30_000), "EX01", FILTER_SETS * TIMES,
        "128 shared filter sets; counted by distinct root concept",
        requests=None)
    notes["snomed/snomed-expand.json"][0]["distinct_inputs"] = len({e["concept"] for e in pools["snomed/snomed-expand.json"]})

    def member_with_attribute(r):
        concept = r.choice(sct.with_attributes)
        attribute, value = r.choice(sct.attributes[concept])
        return concept, {"property": attribute, "op": "=", "value": sct.code[value]}

    def hierarchy(r, op, concept=None, proper=False):
        concept = concept if concept is not None else r.choice(sct.active)
        root = sct.root_of(r, concept, proper=proper)
        return {"property": "concept", "op": op, "value": sct.code[root]}

    r = rng(seed, "hierarchy")
    page = [(10, 191), (100, 30), (20, 25), (1000, 10)]

    def hierarchy_entry():
        kind = weighted(r, [("down", 80), ("up", 80), ("down-attribute", 71), ("down-or", 15), ("up-or", 10)])
        up = lambda: {"property": "concept", "op": "generalizes", "value": sct.code[r.choice(sct.active)]}
        if kind == "down":
            include = [[hierarchy(r, "descendent-of", proper=True)]]
        elif kind == "up":
            include = [[up()]]
        elif kind == "down-attribute":
            concept, attribute = member_with_attribute(r)
            include = [[hierarchy(r, "descendent-of", concept, proper=True), attribute]]
        elif kind == "down-or":
            include = [[hierarchy(r, "descendent-of", proper=True)], [hierarchy(r, "descendent-of", proper=True)]]
        else:
            include = [[up()], [up()]]
        return {"count": weighted(r, page), "include": include}

    put("snomed/snomed-hierarchy.json", distinct(hierarchy_entry, 20_000), "EX02", FILTER_SETS * TIMES,
        "128 shared filter sets")

    r = rng(seed, "intensional")
    page5 = [(10, 533), (100, 330), (20, 76), (1000, 15)]

    def intensional_entry():
        kind = weighted(r, [("isa-attribute", 370), ("attribute", 210), ("two-attributes", 203),
                            ("isa", 95), ("attribute-or", 56), ("isa-or", 20)])
        if kind == "isa-attribute":
            concept, attribute = member_with_attribute(r)
            include = [[hierarchy(r, "is-a", concept), attribute]]
        elif kind == "attribute":
            include = [[member_with_attribute(r)[1]]]
        elif kind == "two-attributes":
            concept = r.choice(sct.with_attributes)
            pairs = sct.attributes[concept]
            if len(pairs) < 2:
                return None
            include = [[{"property": a, "op": "=", "value": sct.code[v]} for a, v in r.sample(pairs, 2)]]
        elif kind == "isa":
            include = [[hierarchy(r, "is-a")]]
        elif kind == "attribute-or":
            include = [[member_with_attribute(r)[1]], [member_with_attribute(r)[1]]]
        else:
            include = [[hierarchy(r, "is-a")], [hierarchy(r, "is-a")]]
        return {"count": weighted(r, page5), "include": include}

    put("snomed/snomed-intensional.json", distinct(intensional_entry, 20_000), "EX05", FILTER_SETS * TIMES,
        "128 shared filter sets")

    # ── Text search ─────────────────────────────────────────────────────────
    sct_words = Vocabulary(sct.terms)
    mix = [("rare", 22), ("broad", 23), ("prefix", 15), ("two", 25), ("three", 15)]
    r = rng(seed, "filter-terms")
    put("snomed/filter-terms.json", distinct(lambda: sct_words.text(r, mix), 24_000), "EX03",
        RANKED_TEXT_LISTS * TIMES, "ranked text layer holds 2,048 lists per edition")

    loinc_words = Vocabulary([d for (d,) in loinc_db.execute(
        "select display from concept where active = 1 and display is not null order by id")])
    rx_words = Vocabulary([d for (d,) in rx_db.execute(
        "select display from concept where active = 1 and display is not null order by id")])
    r = rng(seed, "multi-system")
    multi_mix = [("rare", 30), ("broad", 40), ("two", 20), ("three", 10)]

    def multi_entry():
        systems = weighted(r, [((SNOMED, LOINC), 900), ((SNOMED, LOINC, RXNORM), 516),
                               ((SNOMED, RXNORM), 232), ((LOINC, RXNORM), 54)])
        source = {SNOMED: sct_words, LOINC: loinc_words, RXNORM: rx_words}[r.choice(systems)]
        return {"filter": source.text(r, multi_mix), "systems": list(systems),
                "count": weighted(r, [(10, 765), (200, 765), (400, 172)])}

    multi = distinct(multi_entry, 30_000)
    put("multi/multi-system-text.json", multi, "EX07", RANKED_TEXT_LISTS * TIMES,
        "ranked text layer holds 2,048 lists per edition; counted by distinct filter text")
    notes["multi/multi-system-text.json"][0]["distinct_inputs"] = len({e["filter"] for e in multi})
    notes["multi/multi-system-text.json"][0]["meets_10x"] = len({e["filter"] for e in multi}) >= RANKED_TEXT_LISTS * TIMES

    r = rng(seed, "combined")

    def combined_entry():
        concept, attribute = member_with_attribute(r)
        words = words_of(sct.display[concept])
        if not words:
            return None
        kind = weighted(r, [("word", 60), ("prefix", 20), ("two", 20)])
        start = r.randrange(len(words))
        if kind == "two" and len(words) > 1:
            start = r.randrange(len(words) - 1)
            text = " ".join(words[start:start + 2])
        elif kind == "prefix" and len(words[start]) > 4:
            text = words[start][: r.randint(4, 5)]
        else:
            text = words[start]
        return {"count": r.choice((10, 25, 50)), "textFilter": text,
                "include": [[hierarchy(r, "is-a", concept), attribute]]}

    put("snomed/snomed-combined.json", distinct(combined_entry, 20_000), "EX08", FILTER_SETS * TIMES,
        "128 shared filter sets")

    # ── Installed enumerated ValueSets ──────────────────────────────────────
    r = rng(seed, "value-sets")
    large, small = [], []
    for value_set in packages["ValueSet"]:
        url = value_set.get("url", "")
        if not url.startswith("http://cts.nlm.nih.gov/fhir/ValueSet/"):
            continue
        includes = value_set.get("compose", {}).get("include", [])
        if not includes or any(i.get("system") not in (SNOMED, LOINC, RXNORM) or "filter" in i or "valueSet" in i
                               for i in includes):
            continue
        displays = [c.get("display", "") for i in includes for c in i.get("concept", ())]
        if len(displays) >= 1024:
            large.append((url, displays))
        elif len(displays) >= 20:
            small.append((url, displays))
    chosen = large + r.sample(small, min(len(small), 2000))
    entries = []
    for url, displays in chosen:
        for _ in range(4 if len(displays) >= 1024 else 2):
            entry = {"url": url, "count": weighted(r, [(100, 53), (20, 43), (10, 10), (1000, 10)])}
            if r.random() < 0.74:
                words = words_of(r.choice(displays))
                if words:
                    word = r.choice(words)
                    entry["filter"] = word if r.random() < 0.7 or len(word) < 5 else word[: r.randint(3, 5)]
            entries.append(entry)
    entries = distinct(iter(entries).__next__, len(entries), limit=len(entries))
    r.shuffle(entries)
    put("vsac/vsac-entries.json", entries, "EX04", LISTED_VALUE_SETS * TIMES,
        "128 installed ValueSet lists (lists of 1,024 to 60,000 concepts are stored); "
        "counted by distinct ValueSet of that size", requests=len(large))
    notes["vsac/vsac-entries.json"][0].update(
        {"value_sets_1024_or_more": len(large), "value_sets_20_to_1023": len(chosen) - len(large)})

    # ── RxNorm intensional ──────────────────────────────────────────────────
    r = rng(seed, "rxnorm")
    rx_code = dict(rx_db.execute("select id, code from concept where active = 1"))
    props = dict(rx_db.execute("select id, code from property where cs_id = (select cs_id from code_system where served = 1)"))
    wanted = {pid: code for pid, code in props.items() if code in ("has_ingredient", "tradename_of", "has_dose_form")}
    links = collections.defaultdict(list)
    for source, pid, target in rx_db.execute(
        f"select distinct subject_id, property_id, target_id from link where active = 1 "
        f"and property_id in ({','.join(map(str, sorted(wanted)))}) order by 1, 2, 3"
    ):
        if source in rx_code and target in rx_code:
            links[source].append((wanted[pid], "CUI:" + rx_code[target]))
    tty_id = next(pid for pid, code in props.items() if code == "TTY")
    tty = {}
    for concept, value in rx_db.execute(
        "select subject_id, value from literal where active = 1 and property_id = ? order by 1, 2", (tty_id,)
    ):
        tty.setdefault(concept, value)
    linked = sorted(links)
    by = lambda name: sorted(c for c in linked if any(p == name for p, _ in links[c]))
    having = {name: by(name) for name in wanted.values()}

    def rx_clause(concept, name):
        if name == "TTY":
            return {"property": "TTY", "op": "=", "value": tty[concept]} if concept in tty else None
        values = [v for p, v in links[concept] if p == name]
        return {"property": name, "op": "=", "value": r.choice(values)} if values else None

    def rx_group(names):
        pool = having[next(n for n in names if n != "TTY")] if any(n != "TTY" for n in names) else sorted(tty)
        for _ in range(50):
            concept = r.choice(pool)
            clauses = [rx_clause(concept, n) for n in names]
            if all(clauses):
                return clauses
        return None

    def rx_entry():
        shape = weighted(r, [((("TTY",),), 11), ((("tradename_of",),), 7), ((("has_ingredient",),), 5),
                             ((("has_ingredient", "has_dose_form"),), 4), ((("TTY", "has_ingredient"),), 3),
                             ((("TTY", "tradename_of"),), 2), ((("TTY", "has_dose_form"),), 2),
                             ((("TTY", "has_dose_form"),) * 2, 2), ((("tradename_of",),) * 2, 1),
                             ((("TTY", "tradename_of"),) * 2, 1), ((("TTY", "has_ingredient"),) * 2, 1)])
        include = [rx_group(names) for names in shape]
        if not all(include):
            return None
        return {"count": weighted(r, [(10, 26), (100, 8), (1000, 2), (20, 2), (50, 1)]), "include": include}

    put("rxnorm/rxnorm-intensional.json", distinct(rx_entry, 20_000), "EX06", FILTER_SETS * TIMES,
        "128 shared filter sets")

    # ── Write once ──────────────────────────────────────────────────────────
    digests = {}
    for name in sorted(pools):
        path = out / name
        path.parent.mkdir(parents=True, exist_ok=True)
        data = json.dumps(pools[name], ensure_ascii=False, separators=(",", ":")).encode()
        path.write_bytes(data)
        digests[name] = hashlib.sha256(data).hexdigest()
    record = {
        "label": args.label,
        "seed": seed,
        "generator_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "manifest": str(manifest_path),
        "editions": sorted(editions.values(), key=lambda e: (e["uri"], e["version"])),
        "packages": [Path(p).name for p in manifest["resources"]],
        "snomed_words": len(sct_words.words),
        "pools": {name: {"sha256": digests[name], "cases": notes[name]} for name in sorted(pools)},
    }
    (out / "POOLS.json").write_text(json.dumps(record, indent=1) + "\n")
    for name in sorted(pools):
        for note in notes[name]:
            print(f"{note['case']}  {name:36} entries {note['entries']:>7}  distinct {note['distinct_requests']:>7}"
                  f"  needed {note['needed_for_10x']:>6}  {'ok' if note['meets_10x'] else 'SHORT'}")


if __name__ == "__main__":
    main()
