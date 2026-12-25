"""Index a private nginx capture, keeping session boundaries and safe replay headers."""

import argparse
import collections
import gzip
import hashlib
import json
import os
import re
import sqlite3
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

ALLOWED = re.compile(
    r"^/(r[345])/(?:(?:ValueSet|CodeSystem|ConceptMap)(?:/[A-Za-z0-9.-]+)?/\$(?:validate-code|batch-validate-code|expand|lookup|subsumes|translate)|\$cache-control|metadata)$"
)

READ = re.compile(r"^/(r[345])/(?:ValueSet|CodeSystem|ConceptMap)/[A-Za-z0-9.-]+$")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def resource_key(r):
    return (
        r["resourceType"],
        r.get("url") or r.get("id") or "",
        r.get("version") or "",
    )


def supplied(doc):
    result = []
    for names in [("tx-resource",), ("valueSet", "codeSystem")]:
        for p in doc.get("parameter", []):
            r = p.get("resource") or {}
            if p.get("name") not in names or r.get("resourceType") not in (
                "CodeSystem",
                "ValueSet",
                "ConceptMap",
            ):
                continue
            if names[0] == "tx-resource" or r.get("url"):
                result.append(r)
    return result


def is_supported_body_ctype(ctype):
    c = (ctype or "").lower()
    return "json" in c or "xml" in c


def index(root, dest):
    if dest.exists():
        raise FileExistsError(dest)
    db = sqlite3.connect(dest)
    db.executescript("""
    pragma journal_mode=off;
    create table bodies(id text primary key, sha text, n integer) without rowid;
    create table calls(seq integer primary key,id text,rel text,sid text,kind text,method text,path text,
        st integer,started integer,finished integer,sha text,n integer,lang text,ctype text,
        accept text,ua text,resp_ctype text);
    create table skipped(reason text,n integer);
    create table meta(root text);
    """)
    db.execute("insert into meta values(?)", (str(root.resolve()),))
    try:
        from orjson import loads
    except ImportError:
        loads = json.loads
    files = sorted(root.glob("capture-*.jsonl"))
    if not files:
        raise ValueError("no capture files")
    for f in sorted(root.glob("bodies-index-*.jsonl")):
        with f.open("rb") as fh:
            for line in fh:
                r = loads(line)
                if r.get("body_sha256"):
                    db.execute(
                        "insert into bodies values(?,?,?)",
                        (r["request_id"], r["body_sha256"], r["body_bytes"]),
                    )
    counts = collections.Counter()
    for f in files:
        with f.open("rb") as fh:
            for line in fh:
                r = loads(line)
                path = r.get("target") or ""
                verb = r.get("method")
                base = path.partition("?")[0]
                m = ALLOWED.fullmatch(base)
                if verb == "GET" and not m:
                    m = READ.fullmatch(base)
                if verb not in ("GET", "POST") or not m:
                    counts["outside R3/R4/R5 read operations"] += 1
                    continue
                hdr, resp = (
                    {k.lower(): v for k, v in r[a + "_headers"]}
                    for a in ("request", "response")
                )
                query = parse_qs(urlsplit(path).query, keep_blank_values=True)
                if any(
                    k.lower() != "x-system-cache-id"
                    and re.search(
                        r"token|password|secret|api[-_]?key|cache-id|authorization",
                        k,
                        re.I,
                    )
                    for k in query
                ):
                    counts["private/legacy query"] += 1
                    continue
                kind = "call"
                if "$cache-control" in m[0]:
                    kind = query.get("mode", [""])[0]
                    if kind not in ("start", "end", "check"):
                        counts["unknown control"] += 1
                        continue
                cid = (resp if kind == "start" else hdr).get("x-cache-id")
                if kind != "call" and not cid:
                    counts["unmapped control"] += 1
                    continue
                sid = digest(cid.encode())[:20] if cid else None
                t = round(float(r["msec"]) * 1000)
                sha, n = db.execute(
                    "select sha,n from bodies where id=?", (r["request_id"],)
                ).fetchone() or (None, 0)
                ctype = hdr.get("content-type")
                if (
                    (verb == "POST" and not sha)
                    or hdr.get("content-encoding")
                    or (sha and n and not is_supported_body_ctype(ctype))
                ):
                    kind = "missing"
                resp_ctype = (
                    r.get("sent_http_content_type")
                    or resp.get("content-type")
                    or None
                )
                db.execute(
                    "insert into calls values(NULL,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                    (
                        r["request_id"],
                        m[1],
                        sid,
                        kind,
                        verb,
                        path,
                        r["status"],
                        t - r["duration_ms"],
                        t,
                        sha,
                        n,
                        hdr.get("accept-language"),
                        ctype,
                        hdr.get("accept"),
                        hdr.get("user-agent"),
                        resp_ctype,
                    ),
                )
    db.executemany("insert into skipped values(?,?)", counts.items())
    db.executescript("""
    drop table bodies;
    create index by_id on calls(rel,sid,started,seq);
    create view sessions as select rel,sid,sum(kind='start') starts,sum(kind='end') ends,
      sum(kind='call') jobs,sum(kind='missing') missing,sum(n) bytes,max(n) largest,
      min(started) first,max(finished) last from calls where sid is not null group by rel,sid;
    """)
    print(
        counts,
        db.execute("select rel,kind,count(*) from calls group by 1,2").fetchall(),
    )
    db.close()


def raw(root, sha):
    if not sha:
        return b""
    if not re.fullmatch("[0-9a-f]{64}", sha):
        raise ValueError("invalid digest")
    with gzip.open(root / "bodies" / (sha + ".gz")) as f:
        b = f.read()
    if digest(b) != sha:
        raise ValueError("invalid body")
    return b


if __name__ == "__main__":
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("capture", type=Path)
    p.add_argument("index", type=Path)
    a = p.parse_args()
    index(a.capture, a.index)
