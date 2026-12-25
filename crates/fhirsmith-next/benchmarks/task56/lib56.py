"""Shared helpers for task 56: request sending, answer summaries, input extraction."""
import http.client, json, time, urllib.parse


def op_of(path):
    p = path.split("?")[0]
    for k in ("$expand", "$lookup", "$validate-code", "$subsumes", "$translate"):
        if p.endswith(k):
            return k
    return "search"


class Client:
    def __init__(self, base, timeout):
        u = urllib.parse.urlparse(base)
        self.host, self.port, self.prefix, self.timeout = u.hostname, u.port, u.path.rstrip("/"), timeout
        self.conn = None

    def send(self, wire):
        """returns (seconds, status or None, body bytes or error text)"""
        hdr = {"Accept": "application/fhir+json"}
        hdr.update(wire.get("headers") or {})
        body = wire.get("body")
        t0 = time.perf_counter()
        try:
            if self.conn is None:
                self.conn = http.client.HTTPConnection(self.host, self.port, timeout=self.timeout)
            self.conn.request(wire.get("method", "GET"), self.prefix + wire["path"],
                              body=body.encode() if body else None, headers=hdr)
            r = self.conn.getresponse()
            data = r.read()
            return time.perf_counter() - t0, r.status, data
        except Exception as e:  # timeout / reset: drop the connection, report as transport
            try:
                self.conn.close()
            except Exception:
                pass
            self.conn = None
            return time.perf_counter() - t0, None, repr(e)[:200]


def _params(j):
    out = {}
    for p in j.get("parameter") or []:
        out.setdefault(p.get("name"), []).append(p)
    return out


def _val(p):
    for k, v in p.items():
        if k.startswith("value"):
            return v
    return None


def summarize(op, status, data):
    """Compact answer summary used for the oracle comparison."""
    s = {"status": status}
    if status is None:
        s["transport"] = data if isinstance(data, str) else ""
        return s
    try:
        j = json.loads(data)
    except Exception:
        s["unparsed"] = True
        return s
    if status >= 400 or not isinstance(j, dict):
        return s
    if op == "$expand":
        e = j.get("expansion") or {}
        s["total"] = e.get("total")
        rows = []

        def walk(cs):
            for c in cs or []:
                if "code" in c:
                    rows.append([c.get("system"), c.get("code"), c.get("display")])
                walk(c.get("contains"))
        walk(e.get("contains"))
        s["rows"] = rows
    elif op == "$lookup":
        p = _params(j)
        s["display"] = _val(p["display"][0]) if p.get("display") else None
    elif op == "$validate-code":
        p = _params(j)
        s["result"] = _val(p["result"][0]) if p.get("result") else None
        s["display"] = _val(p["display"][0]) if p.get("display") else None
    elif op == "$subsumes":
        p = _params(j)
        s["outcome"] = _val(p["outcome"][0]) if p.get("outcome") else None
    elif op == "$translate":
        p = _params(j)
        s["result"] = _val(p["result"][0]) if p.get("result") else None
        t = set()
        for m in p.get("match") or []:
            for part in m.get("part") or []:
                if part.get("name") == "concept":
                    c = _val(part) or {}
                    t.add(f"{c.get('system')}|{c.get('code')}")
        s["targets"] = sorted(t)
    else:
        s["total"] = j.get("total")
        s["entries"] = sorted(f"{(e.get('resource') or {}).get('url')}|{(e.get('resource') or {}).get('version')}"
                              for e in j.get("entry") or [])
    return s


def klass(op, s):
    """Class of a request from the oracle summary."""
    st = s.get("status")
    if st is None:
        return "unanswered"
    if st >= 400:
        return "error"
    if op == "$expand":
        return "full" if s.get("rows") else "empty"
    if op == "search":
        return "full" if s.get("entries") else "empty"
    if op in ("$validate-code", "$translate"):
        return "full" if s.get("result") is True else "negative"
    return "full"


def has_text_filter(wire):
    q = urllib.parse.parse_qs(urllib.parse.urlparse(wire["path"]).query)
    if q.get("filter"):
        return True
    if wire.get("body"):
        try:
            return any(p.get("name") == "filter" for p in json.loads(wire["body"]).get("parameter") or [])
        except Exception:
            return False
    return False


def compare(op, wire, o, s):
    """Difference kinds of summary s against oracle summary o (empty list = same answer)."""
    if s.get("status") is None:
        return ["transport"]
    if s.get("unparsed"):
        return ["status"] if s["status"] != o.get("status") else ["unparsed"]
    if s["status"] != o.get("status"):
        return ["status"]
    if s["status"] >= 400:
        return []
    k = []
    if op == "$expand":
        ot, st = o.get("total"), s.get("total")
        if (ot is None) != (st is None):
            k.append("total omitted")
        elif ot != st:
            k.append("total")
        orows, srows = o.get("rows") or [], s.get("rows") or []
        oc, sc = [tuple(r[:2]) for r in orows], [tuple(r[:2]) for r in srows]
        if len(oc) != len(sc):
            k.append("row count")
        elif set(oc) != set(sc):
            q = urllib.parse.parse_qs(urllib.parse.urlparse(wire["path"]).query)
            cnt = None
            if q.get("count"):
                cnt = int(q["count"][0])
            elif wire.get("body"):
                for p in json.loads(wire["body"]).get("parameter") or []:
                    if p.get("name") == "count":
                        cnt = _val(p)
            trunc = cnt is not None and len(oc) == cnt and (ot is None or st is None or (ot == st and ot > len(oc)))
            k.append("codes (truncated page)" if trunc else "codes (complete page)")
        else:
            if has_text_filter(wire) and oc != sc:
                k.append("order")
            od = {tuple(r[:2]): r[2] for r in orows}
            if any(od.get(tuple(r[:2])) != r[2] for r in srows):
                k.append("display")
    elif op == "$lookup":
        if o.get("display") != s.get("display"):
            k.append("display")
    elif op == "$validate-code":
        if o.get("result") != s.get("result"):
            k.append("result")
        elif o.get("display") is not None and o.get("display") != s.get("display"):
            k.append("display")
    elif op == "$subsumes":
        if o.get("outcome") != s.get("outcome"):
            k.append("result")
    elif op == "$translate":
        if o.get("result") != s.get("result"):
            k.append("result")
        elif o.get("targets") != s.get("targets"):
            k.append("targets")
    else:
        if o.get("total") != s.get("total"):
            k.append("total")
        if o.get("entries") != s.get("entries"):
            k.append("codes (complete page)")
    return k


def inputs_of(case, wire):
    """Distinct catalog inputs a request names: list of (resource type, canonical url)."""
    u = urllib.parse.urlparse(wire["path"])
    q = {k: v[0] for k, v in urllib.parse.parse_qs(u.query).items()}
    op = op_of(wire["path"])
    out = []

    def implicit(url):
        for mark in ("?fhir_vs", "?fhir_cm"):
            if mark in url:
                return url.split(mark)[0]
        return None
    if op == "search":
        return out  # the search itself is the probe
    if q.get("system"):
        out.append(("CodeSystem", q["system"]))
    if q.get("url"):
        base = implicit(q["url"])
        if base:
            out.append(("CodeSystem", base))
        elif op == "$translate":
            out.append(("ConceptMap", q["url"]))
        elif op in ("$expand", "$validate-code") and "/ValueSet/" in u.path:
            out.append(("ValueSet", q["url"]))
        else:
            out.append(("CodeSystem", q["url"]))
    if wire.get("body"):
        for p in json.loads(wire["body"]).get("parameter") or []:
            if p.get("name") == "valueSet":
                for inc in ((p.get("resource") or {}).get("compose") or {}).get("include") or []:
                    if inc.get("system"):
                        out.append(("CodeSystem", inc["system"]))
                    for vs in inc.get("valueSet") or []:
                        out.append(("ValueSet", vs))
            elif p.get("name") == "url":
                out.append(("ValueSet", _val(p)))
            elif p.get("name") == "system":
                out.append(("CodeSystem", _val(p)))
    return sorted(set(out))
