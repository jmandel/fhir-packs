"""Write a terminology file in the shared format `tx-terminology/1` (FHIRsmith
`tx/sqlite-v2/README.md`, schema `tx/importers/sqlite-v2/schema.sql`) from Python converters.

A converter numbers its concepts itself (active first: ids 1..A active, A+1..N inactive), writes
the fact tables with final ids through `Writer`, and calls `finish`. `finish` fills the catalog's
computed columns (n_rows, subject_kind, target_kind) from the rows, creates the fact indexes,
writes meta (format, languages, provenance), then runs the JS index builder (`indexes.js`: every
ix_* table except the rows the converter lists in `derived-by-importer`, then ANALYZE with
sqlite_stat1 only), VACUUMs and checks the file. The schema is read from the JS checkout, so the
file has exactly the shared column set.
"""
import datetime
import json
import os
from pathlib import Path
import sqlite3
import struct
import subprocess
import sys

FORMAT = "tx-terminology/1"
USER_VERSION = 1
BLOCK = 1024
CATALOG_COLUMNS = ("id", "cs_id", "code", "uri", "display", "concept_id", "shape", "role", "fhir_type",
                   "subsumption", "closure_from", "filterable", "refinable", "wildcard", "inverse_of",
                   "by_target", "by_subject", "ordered", "filter_ops", "report", "fields")


def schema_sections(js):
    """schema.sql of the JS checkout: {facts, fact-indexes, ix}"""
    ddl = (Path(js) / "tx/importers/sqlite-v2/schema.sql").read_text()
    out, name, part = {}, None, []
    for line in ddl.splitlines(keepends=True):
        s = line.strip()
        if s in ("-- @facts", "-- @fact-indexes", "-- @ix"):
            if name:
                out[name] = "".join(part)
            name, part = s[4:], []
        elif name:
            part.append(line)
    out[name] = "".join(part)
    return out


def id_value(v):
    """An identifier value as the format stores it: INTEGER when a canonical decimal integer."""
    t = str(v)
    if t == "0" or (t.isdigit() and t.isascii() and not t.startswith("0") and len(t) <= 19 and int(t) < 2 ** 63):
        return int(t)
    return t


def order_blocks(values):
    """(block, little-endian uint32 data) rows of an ix_order array"""
    return [(b, struct.pack(f"<{len(values[b * BLOCK:(b + 1) * BLOCK])}I", *values[b * BLOCK:(b + 1) * BLOCK]))
            for b in range((len(values) + BLOCK - 1) // BLOCK)]


class Writer:
    def __init__(self, dest, js):
        self.dest = Path(dest).resolve()
        self.js = Path(js).resolve()
        self.tmp = self.dest.with_name(self.dest.name + ".tmp")
        self.tmp.unlink(missing_ok=True)
        self.schema = schema_sections(js)
        self.db = sqlite3.connect(self.tmp)
        self.db.executescript("PRAGMA page_size=4096; PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;")
        self.db.executescript(self.schema["facts"])
        self.db.execute(f"PRAGMA user_version={USER_VERSION}")
        self.db.execute("BEGIN")
        self.meta = {}
        self.properties = []
        self.derived = []

    def property(self, code, shape, **kw):
        """a catalog row; returns its id. kw: the catalog columns (fields as a list)."""
        row = {"id": len(self.properties) + 1, "cs_id": 1, "code": code, "shape": shape, "subsumption": 0,
               "filterable": 1, "refinable": 0, "wildcard": 0, "by_target": 0,
               "by_subject": 1 if shape == "identifier" else 0, "ordered": 0}
        for k, v in kw.items():
            if k not in CATALOG_COLUMNS:
                raise ValueError(f"property {code}: unknown column {k}")
            row[k] = json.dumps(v) if k in ("fields", "filter_ops") and v is not None else v
        self.properties.append(row)
        return row["id"]

    def behaviour(self, key, value):
        self.meta[f"behaviour.{key}"] = json.dumps(value, ensure_ascii=False)

    def order(self, name, values, reached=None):
        """an ix_order array the converter derives (meta derived-by-importer)"""
        self.db.execute("CREATE TABLE IF NOT EXISTS ix_order (name TEXT, block INTEGER, data BLOB, "
                        "PRIMARY KEY (name, block)) WITHOUT ROWID")
        self.db.executemany("INSERT INTO ix_order VALUES (?,?,?)", [(name, b, d) for b, d in order_blocks(values)])
        self.derived.append({"table": "ix_order", "name": name})
        if reached is not None:
            self.meta[f"ix.ix_order.{name}.reached"] = str(reached)

    def finish(self, importer, sources, summary):
        db = self.db
        n = db.execute("SELECT concept_count FROM code_system WHERE served=1").fetchone()[0]
        stats = {}
        for sql in ("SELECT property_id,count(*),min(subject_id),max(subject_id),min(target_id),max(target_id) FROM link GROUP BY 1",
                    "SELECT property_id,count(*),min(subject_id),max(subject_id),NULL,NULL FROM literal GROUP BY 1",
                    "SELECT property_id,count(*),min(subject_id),max(subject_id),NULL,NULL FROM identifier GROUP BY 1",
                    "SELECT relation_id,count(*),min(subject_id),max(subject_id),min(target_id),max(target_id) FROM record GROUP BY 1"):
            for pid, c, a, b, x, y in db.execute(sql):
                s = stats.setdefault(pid, [0, [], []])
                s[0] += c
                s[1] += [a, b]
                if x is not None:
                    s[2] += [x, y]

        def kind(vals):
            if not vals:
                return None
            lo, hi = min(vals), max(vals)
            return "concept" if hi <= n else "item" if lo > n else "both"
        for p in self.properties:
            c, s, t = stats.get(p["id"], [0, [], []])
            p["n_rows"] = c
            p["subject_kind"] = kind(s)
            p["target_kind"] = kind(t) if p["shape"] in ("link", "both", "record") else None
            cols = list(CATALOG_COLUMNS) + ["n_rows", "subject_kind", "target_kind"]
            db.execute(f"INSERT INTO property ({','.join(cols)}) VALUES ({','.join('?' * len(cols))})",
                       [p.get(k) for k in cols])
        db.execute("COMMIT")
        db.executescript(self.schema["fact-indexes"])
        bad = db.execute("SELECT (SELECT count(*) FROM concept) <> ? OR "
                         "(SELECT count(*) FROM concept WHERE active <> (id <= (SELECT active_count FROM code_system WHERE served=1))) OR "
                         "(SELECT count(*) FROM item WHERE id <= ?)", (n, n)).fetchone()[0]
        if bad:
            raise ValueError(f"{self.tmp}: concept numbering is not active-first 1..N, or an item id is not above N")
        meta = dict(self.meta)
        meta["format"] = FORMAT
        meta["languages"] = json.dumps([r[0] for r in db.execute(
            "SELECT language FROM item WHERE cs_id=1 AND language IS NOT NULL GROUP BY language ORDER BY min(id)")])
        if self.derived:
            meta["derived-by-importer"] = json.dumps(self.derived)
        meta["provenance.importer"] = importer
        meta["provenance.builtAt"] = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="milliseconds")
        meta["provenance.python"] = sys.version.split()[0]
        meta["provenance.sources"] = json.dumps(sources)
        meta["provenance.importerStats"] = json.dumps(summary)
        db.executemany("INSERT OR REPLACE INTO meta VALUES (?,?)", sorted(meta.items()))
        db.commit()
        db.close()
        # the ix_* tables (and ANALYZE, stat1 only) by the JS index builder, from the facts
        run = subprocess.run([os.environ.get("NODE", "node"), "--max-old-space-size=8192", str(self.js / "tx/importers/sqlite-v2/indexes.js"),
                              str(self.tmp)], cwd=self.js, capture_output=True, text=True)
        if run.returncode:
            raise RuntimeError(f"indexes.js failed: {run.stderr[-2000:]}")
        ix = json.loads(run.stdout.strip().splitlines()[-1])
        db = sqlite3.connect(self.tmp)
        db.execute("DROP TABLE IF EXISTS sqlite_stat4")
        db.commit()
        db.execute("PRAGMA journal_mode=DELETE")
        db.execute("VACUUM")
        stat = [r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE name LIKE 'sqlite_stat%' ORDER BY 1")]
        check = db.execute("PRAGMA integrity_check").fetchone()[0]
        uv = db.execute("PRAGMA user_version").fetchone()[0]
        db.close()
        if check != "ok" or stat != ["sqlite_stat1"] or uv != USER_VERSION:
            raise ValueError(f"{self.tmp}: integrity {check}, statistics {stat}, user_version {uv}")
        os.replace(self.tmp, self.dest)
        return {"indexes": ix, "fileBytes": self.dest.stat().st_size}
