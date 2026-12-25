"""Independent source facts for the pinned Round 0 expansion and translation pools."""

from contextlib import closing
from functools import lru_cache
from hashlib import sha256
import json
from pathlib import Path
import sqlite3

from audit_tx_benchmark_maps import REFSET, SCT, associations

FILES = {
    "EX02": "snomed/snomed-hierarchy.json",
    "EX04": "vsac/vsac-entries.json",
    "EX05": "snomed/snomed-intensional.json",
    "CM01": "conceptmap/snomed-replacedby.json",
    "CM02": "conceptmap/cm-packages.json",
}
UPSTREAM = "78bdffa769e21ac5d654f5dad412d1becf9d7e57"
JS_ORACLE = "32e35f4d7aac726148d812155359467cd7d6c48b"
INTERNATIONAL = SCT + "/900000000000207008/version/20260701"


def read(path):
    return json.loads(path.read_bytes())


def digest(value):
    return sha256(
        json.dumps(
            value, ensure_ascii=False, separators=(",", ":"), sort_keys=True
        ).encode()
    ).hexdigest()


def file_hash(path):
    h = sha256()
    with path.open("rb") as fp:
        for chunk in iter(lambda: fp.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def database(path):
    return sqlite3.connect(path.resolve().as_uri() + "?mode=ro&immutable=1", uri=True)


def source_inventory(manifest, pools):
    """Hash installed edition contents and exact relevant package resources, including collisions."""
    cfg = read(manifest)
    editions, located = [], {}
    for spec in cfg["editions"]:
        path = Path(spec["path"] if isinstance(spec, dict) else spec)
        path = manifest.parent / path
        with closing(database(path)) as db:
            system, version = db.execute(
                "SELECT uri,version FROM code_system WHERE served=1"
            ).fetchone()
        editions.append([system, version, file_hash(path)])
        located[system, version] = path
    wanted = {("ValueSet", r["url"]) for r in pools["EX04"]} | {
        ("ConceptMap", r["url"]) for r in pools["CM02"]
    }
    resources, documents, packages = [], {}, []
    for p in cfg["resources"]:
        root = manifest.parent / (p if isinstance(p, str) else p["path"])
        folder = root / "package" if (root / "package").is_dir() else root
        meta = read(folder / "package.json")
        # Mirror Manifest::package_files: include every potential installed override,
        # supplement and Bundle even when it is absent from the package index.
        loaded = sorted(
            f
            for f in folder.glob("*.json")
            if f.is_file()
            and f.name.startswith(
                ("CodeSystem-", "ValueSet-", "ConceptMap-", "Bundle-")
            )
        )
        packages.append(
            [
                meta["name"],
                meta["version"],
                len(loaded),
                digest([[f.name, file_hash(f)] for f in loaded]),
            ]
        )
        for it in read(folder / ".index.json")["files"]:
            key = it.get("resourceType"), it.get("url")
            if key in wanted:
                file = folder / it["filename"]
                doc = read(file)
                if (doc["resourceType"], doc["url"]) != key or key in documents:
                    raise ValueError(f"Ambiguous package source for {key}")
                documents[key] = doc
                resources.append(
                    [
                        *key,
                        doc.get("version"),
                        file_hash(file),
                        meta["name"],
                        meta["version"],
                    ]
                )
    if documents.keys() != wanted:
        raise ValueError(f"Missing authored sources: {wanted - documents.keys()}")
    # Bind configuration that can select another version or extend a resource.
    operational = {
        "listen",
        "public_base_url",
        "session_db",
        "session_idle_seconds",
        "session_max_bytes",
        "workers",
        "queue",
        "timeout_seconds",
        "max_request_bytes",
        "max_batch_entries",
        "upload_cache_bytes",
        "resources",
        "editions",
        "r5_resources",
    }
    # Unknown settings fail closed. In particular include lexical defaults, global
    # supplements, registries and overrides. A private session is never transmitted.
    options = {k: v for k, v in cfg.items() if k not in operational}
    return (
        {
            "editions": editions,
            "packages": packages,
            "resources": sorted(resources),
            "options": options,
        },
        located,
        documents,
    )


class SnomedMembership:
    """Pool grammar: union of includes, intersections of hierarchy and active exact attribute rows."""

    def __init__(self, path):
        self.db = database(path)
        (cs,) = self.db.execute("SELECT cs_id FROM code_system WHERE served=1").fetchone()
        self.codes = dict(self.db.execute("SELECT code,id FROM concept"))
        self.properties = {
            code: (pid, by_target)
            for code, pid, by_target in self.db.execute(
                "SELECT code,id,by_target FROM property WHERE cs_id=? AND shape IN ('link','both')", (cs,)
            )
        }
        (self.hierarchy,) = self.db.execute(
            "SELECT id FROM property WHERE cs_id=? AND subsumption=1", (cs,)
        ).fetchone()

    @lru_cache(maxsize=512)
    def predicate(self, prop, op, value):
        anchor = self.codes[value]
        if op == "=" and prop in self.properties:
            pid, by_target = self.properties[prop]
            # ix_in holds the links of by_target properties by target; the others are scanned
            table = "ix_in" if by_target else "link"
            q = f"SELECT DISTINCT subject_id FROM {table} WHERE target_id=? AND property_id=? AND active=1"
            return {i for (i,) in self.db.execute(q, (anchor, pid))}
        if prop != "concept" or op not in ("generalizes", "is-a", "descendent-of"):
            raise ValueError(f"No source rule for {(prop, op)}")
        # ancestors through link (by subject), descendants through ix_in (by target)
        table, src, dst = (
            ("link", "subject_id", "target_id")
            if op == "generalizes"
            else ("ix_in", "target_id", "subject_id")
        )
        q = f"""WITH RECURSIVE members(id) AS (SELECT ? UNION SELECT l.{dst}
                  FROM members m JOIN {table} l ON l.{src}=m.id WHERE l.property_id=? AND l.active=1)
                SELECT id FROM members"""
        ids = {i for (i,) in self.db.execute(q, (anchor, self.hierarchy))}
        if op == "descendent-of":
            ids.remove(anchor)
        return ids

    def members(self, entry):
        result = set()
        for clause in entry["include"]:
            predicates = [
                self.predicate(f["property"], f["op"], f["value"]) for f in clause
            ]
            result.update(set.intersection(*predicates))
        return result


def map_targets(case, q, native, documents):
    if case == "CM01":
        if q["url"] != SCT + "?fhir_cm=" + REFSET:
            raise ValueError("Unrecognized association refset")
        return [list(t) for t in sorted(native[q["code"]])]
    resource = documents["ConceptMap", q["url"]]
    elements = [
        e
        for group in resource["group"]
        if (group.get("source"), group.get("target")) == (q["system"], q["target"])
        for e in group["element"]
        if e["code"] == q["code"]
    ]
    if len(elements) != 1 or not elements[0].get("target"):
        raise ValueError(f"Expected an authored element and target for {q}")
    targets = []
    for t in elements[0]["target"]:
        if t.get("equivalence") == "unmatched" and "code" not in t:
            targets.append([None, None, "unmatched"])
        elif (
            t.get("code")
            and t.get("equivalence")
            and t["equivalence"] not in ("disjoint", "unmatched")
        ):
            targets.append([q["target"], t["code"], t["equivalence"]])
        else:
            raise ValueError(f"Unsupported authored target {t!r}")
    return sorted(targets)
