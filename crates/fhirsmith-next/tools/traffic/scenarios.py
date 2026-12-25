"""Construct reproducible session, fully supplied, and negative-control requests."""

import json
import sqlite3
from pathlib import Path
from urllib.parse import parse_qsl

from recording import raw, resource_key, supplied


class XmlFullUnsupported(ValueError):
    """Raised when an XML call cannot be augmented in full-context mode."""


def row_get(row, key, default=None):
    try:
        return row[key]
    except (IndexError, KeyError):
        return default


def call_columns(db):
    return {r[1] for r in db.execute("pragma table_info(calls)")}


def is_xml_body(ctype, body):
    c = (ctype or "").lower()
    if "xml" in c and "json" not in c:
        return True
    return bool(body and body.lstrip().startswith(b"<"))


def connect(index):
    c = sqlite3.connect(index.as_uri() + "?mode=ro", uri=True)
    c.row_factory = sqlite3.Row
    return c


def load_seqs_file(path):
    text = Path(path).read_text().strip()
    if not text:
        raise ValueError("empty seqs file")
    if text[0] in "[{":
        data = json.loads(text)
        if isinstance(data, list):
            raw_seqs = [
                item["seq"] if isinstance(item, dict) else item for item in data
            ]
        elif isinstance(data, dict):
            if "seqs" in data:
                raw_seqs = data["seqs"]
            elif "items" in data:
                raw_seqs = [item["seq"] for item in data["items"]]
            else:
                raise ValueError("seqs manifest must contain 'seqs' or 'items'")
        else:
            raise ValueError("invalid seqs JSON")
    else:
        raw_seqs = [
            int(line.split("#", 1)[0].strip())
            for line in text.splitlines()
            if line.split("#", 1)[0].strip()
        ]
    seqs = [int(s) for s in raw_seqs]
    if not seqs:
        raise ValueError("empty seqs list")
    return seqs


def plan_seqs(index, seqs, rel=None):
    c = connect(index)
    try:
        selected = []
        seen = set()
        for seq in seqs:
            if seq in seen:
                continue
            row = c.execute(
                "select seq, rel, kind from calls where seq=?", (seq,)
            ).fetchone()
            if row is None:
                raise ValueError(f"unknown seq {seq}")
            if rel and row["rel"] != rel:
                continue
            if row["kind"] != "call":
                raise ValueError(f"seq {seq} has kind={row['kind']!r}, expected 'call'")
            seen.add(seq)
            selected.append((None, seq))
    finally:
        c.close()
    if not selected:
        raise ValueError("empty workload")
    return selected


def plan(index, rel, sids, sessions, limit, standalone, closed):
    c = connect(index)
    selected = []
    for row in c.execute(
        "select * from sessions where rel=? and starts=1 and jobs>0 and missing=0 order by first,sid",
        (rel,),
    ):
        if sids and row["sid"] not in sids:
            continue
        if closed and not row["ends"]:
            continue
        if not sids and sessions >= 0 and len(selected) >= sessions:
            break
        selected.append((row["sid"], None))
    if sids and len(sids) != len(selected):
        raise ValueError("unknown, incomplete or filtered session")
    if standalone:
        selected.extend(
            (None, r[0])
            for r in c.execute(
                "select seq from calls where rel=? and sid is null and kind='call' order by seq limit ?",
                (rel, standalone),
            )
        )
    c.close()
    if not selected:
        raise ValueError("empty workload")
    return selected


def rows(db, rel, group, limit):
    sid, seq = group
    if sid is None:
        yield db.execute("select * from calls where seq=?", (seq,)).fetchone()
        return
    calls = 0
    for row in db.execute(
        """select * from calls where rel=? and sid=?
        order by case kind when 'start' then 0 when 'end' then 2 else 1 end,started,seq""",
        (rel, sid),
    ):
        if row["kind"] == "call":
            if calls == limit:
                return
            calls += 1
        yield row


def compact(doc):
    return json.dumps(doc, ensure_ascii=False, separators=(",", ":")).encode()


INT_PARAMS = {"count", "offset", "maxHitCount"}


def as_post(path):
    base, _, query = path.partition("?")
    params = []
    for k, v in parse_qsl(query, keep_blank_values=True):
        if k in INT_PARAMS and v.lstrip("-").isdigit():
            params.append(dict(name=k, valueInteger=int(v)))
        elif v in ("true", "false") and k not in (
            "code",
            "display",
            "filter",
            "version",
            "url",
            "system",
            "valueSetVersion",
            "systemVersion",
        ):
            params.append(dict(name=k, valueBoolean=v == "true"))
        else:
            params.append(dict(name=k, valueString=v))
    return base, {"resourceType": "Parameters", "parameter": params}


def prepare_call(row, root, mode, held, sealed):
    b = raw(root, row["sha"])
    method, path = row["method"], row["path"]
    if not row["sid"] or mode != "full":
        return method, path, b, 0
    if row["kind"] == "end" or row["kind"] == "check":
        return None
    if is_xml_body(row_get(row, "ctype"), b):
        if row["kind"] == "start":
            raise XmlFullUnsupported("xml start unsupported in full mode")
        if held:
            raise XmlFullUnsupported(
                "xml body with session context unsupported in full mode"
            )
        return method, path, b, 0
    doc = json.loads(b) if b else {}
    if row["kind"] == "start":
        held.update((resource_key(r), r) for r in supplied(doc))
        sealed[0] = any(
            str(p.get("valueBoolean", p.get("valueString", "false"))).lower() == "true"
            for p in doc.get("parameter", [])
            if p["name"] == "sealed"
        )
        return None
    if method == "GET" and "$" not in path.partition("?")[0]:
        return method, path, b, 0
    if method == "GET" and held:
        method = "POST"
        path, doc = as_post(path)
    if doc.get("resourceType") != "Parameters":
        if held and not path.split("?")[0].endswith("/metadata"):
            raise ValueError("non-Parameters with context")
        return method, path, b, 0
    current = {resource_key(r): r for r in supplied(doc)}
    extra = [r for k, r in held.items() if k not in current]
    if not sealed[0] and 200 <= row["st"] < 300:
        held.update(current)
    if extra:
        doc.setdefault("parameter", []).extend(
            dict(name="tx-resource", resource=r) for r in extra
        )
        b = compact(doc)
    return method, path, b, len(extra)
