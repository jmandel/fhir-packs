import gzip
import http.server
import json
import sqlite3
import tempfile
import threading
import unittest
from argparse import Namespace
from pathlib import Path
from unittest.mock import MagicMock, patch

import local
import recording
from replay import (
    build_headers,
    cache_id,
    classify_ua,
    is_challenged_response,
    play,
)
from scenarios import (
    XmlFullUnsupported,
    compact,
    load_seqs_file,
    plan_seqs,
    prepare_call,
)
from score import compare


class TestTraffic(unittest.TestCase):
    def setUp(self):
        self.held = {}
        self.sealed = [False]
        self.resource = {"resourceType": "ValueSet", "url": "urn:a", "version": "1"}

    def step(
        self, ps=(), kind="call", st=200, method="POST", path="/r4/ValueSet/$expand"
    ):
        row = dict(sid="session", kind=kind, method=method, path=path, sha=None, st=st)
        with patch(
            "scenarios.raw",
            return_value=compact(dict(resourceType="Parameters", parameter=ps)),
        ):
            return prepare_call(row, None, "full", self.held, self.sealed)

    def test_versions_and_replacement(self):
        self.step([dict(name="valueSet", resource=self.resource)])
        self.step([dict(name="tx-resource", resource=dict(self.resource, version="2"))])
        self.step(
            [dict(name="tx-resource", resource=dict(self.resource, status="active"))]
        )
        r = self.step()
        self.assertEqual(r[3], 2)
        self.assertEqual(
            json.loads(r[2])["parameter"][0]["resource"]["status"], "active"
        )

    def test_sealed_and_get(self):
        self.step(
            [
                dict(name="tx-resource", resource=self.resource),
                dict(name="sealed", valueBoolean=True),
            ],
            "start",
        )
        self.step([dict(name="codeSystem", resource=dict(self.resource, url="urn:b"))])
        r = self.step(
            method="GET", path="/r4/ValueSet/$validate-code?code=true&inferSystem=true"
        )
        self.assertEqual((r[0], r[3]), ("POST", 1))
        self.assertEqual(json.loads(r[2])["parameter"][0]["valueString"], "true")
        self.assertTrue(json.loads(r[2])["parameter"][1]["valueBoolean"])
        self.assertIsNone(self.step(kind="end"))

    def test_rejected(self):
        self.step([dict(name="tx-resource", resource=self.resource)], st=403)
        self.assertFalse(self.held)

    def test_cache_identity(self):
        self.assertEqual(
            cache_id(b'{"parameter":[{"name":"cache-id","valueId":"new"}]}'), "new"
        )

    def test_errors_never_pass(self):
        r = dict(error=None, status=500)
        self.assertEqual(compare(r, r, None, None), ["server-error"])

    def test_plain_read(self):
        self.step([dict(name="valueSet", resource=self.resource)])
        self.assertEqual(self.step(method="GET", path="/r4/ValueSet/abc")[0], "GET")

    def test_integer_query_params_as_post(self):
        self.step([dict(name="valueSet", resource=self.resource)])
        method, path, body, added = self.step(
            method="GET", path="/r4/ValueSet/$expand?count=25&offset=0&activeOnly=true"
        )
        self.assertEqual((method, path, added), ("POST", "/r4/ValueSet/$expand", 1))
        params = {p["name"]: p for p in json.loads(body)["parameter"]}
        self.assertEqual(params["count"]["valueInteger"], 25)
        self.assertEqual(params["offset"]["valueInteger"], 0)
        self.assertTrue(params["activeOnly"]["valueBoolean"])

    def test_offline_manifest_disables_hgvs_and_ecosystem(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td)
            (out / "manifest.json").write_text(
                json.dumps(
                    {
                        "listen": "127.0.0.1:1",
                        "ecosystem": {"registry_url": "https://tx.fhir.org/tx-reg"},
                        "hgvs_validation_url": "https://clinicaltables.nlm.nih.gov/api/hgvs/v3/search",
                    }
                )
            )
            fake_proc = MagicMock()
            fake_proc.poll.return_value = None
            fake_resp = MagicMock()
            fake_resp.status = 200
            fake_resp.read.return_value = b"{}"
            fake_conn = MagicMock()
            fake_conn.getresponse.return_value = fake_resp
            with (
                patch("local.subprocess.Popen", return_value=fake_proc),
                patch("local.http.client.HTTPConnection", return_value=fake_conn),
                patch("local.stop_proc_group"),
            ):
                with local.server(out, "r4", "rust", "rust"):
                    pass
            written = json.loads((out / "rust/manifest.json").read_text())
            self.assertNotIn("ecosystem", written)
            self.assertIn("hgvs_validation_url", written)
            self.assertIsNone(written["hgvs_validation_url"])

    def _make_capture(self, root: Path):
        (root / "bodies").mkdir(parents=True)
        json_body = b'{"resourceType":"Parameters","parameter":[]}'
        xml_body = b'<Parameters xmlns="http://hl7.org/fhir"/>'
        bin_body = b"\x00\x01\x02\x03"

        def write_body(data):
            sha = recording.digest(data)
            with gzip.open(root / "bodies" / f"{sha}.gz", "wb") as fp:
                fp.write(data)
            return sha, len(data)

        j_sha, j_len = write_body(json_body)
        x_sha, x_len = write_body(xml_body)
        b_sha, b_len = write_body(bin_body)

        bodies_index = [
            {"request_id": "req-json-post", "body_sha256": j_sha, "body_bytes": j_len},
            {"request_id": "req-xml-post", "body_sha256": x_sha, "body_bytes": x_len},
            {"request_id": "req-app-xml", "body_sha256": x_sha, "body_bytes": x_len},
            {"request_id": "req-text-xml", "body_sha256": x_sha, "body_bytes": x_len},
            {"request_id": "req-bin-post", "body_sha256": b_sha, "body_bytes": b_len},
            {"request_id": "req-enc-post", "body_sha256": j_sha, "body_bytes": j_len},
        ]
        (root / "bodies-index-00000001.jsonl").write_text(
            "\n".join(json.dumps(r) for r in bodies_index) + "\n"
        )

        browser_ua = (
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 "
            "(KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36"
        )
        captures = [
            {
                "msec": "1700000001.000",
                "duration_ms": 10,
                "request_id": "req-json-post",
                "method": "POST",
                "target": "/r4/CodeSystem/$validate-code",
                "status": 200,
                "sent_http_content_type": "application/fhir+json; charset=utf-8",
                "request_headers": [
                    ["Accept", "application/fhir+json; fhirVersion=4.0"],
                    ["Content-Type", "application/fhir+json; charset=UTF-8"],
                    ["User-Agent", "fhir/publisher fhir-core/7.0.10"],
                ],
                "response_headers": [],
            },
            {
                "msec": "1700000002.000",
                "duration_ms": 15,
                "request_id": "req-xml-post",
                "method": "POST",
                "target": "/r4/CodeSystem/$validate-code",
                "status": 200,
                "sent_http_content_type": "application/fhir+xml; charset=utf-8",
                "request_headers": [
                    ["Accept", "application/fhir+xml"],
                    ["Content-Type", "application/fhir+xml; charset=utf-8"],
                    ["User-Agent", "xml-client/1.0"],
                ],
                "response_headers": [],
            },
            {
                "msec": "1700000003.000",
                "duration_ms": 12,
                "request_id": "req-app-xml",
                "method": "POST",
                "target": "/r4/ValueSet/$expand",
                "status": 200,
                "sent_http_content_type": "application/fhir+xml",
                "request_headers": [
                    ["Accept", "application/xml"],
                    ["Content-Type", "application/xml"],
                ],
                "response_headers": [],
            },
            {
                "msec": "1700000004.000",
                "duration_ms": 12,
                "request_id": "req-text-xml",
                "method": "POST",
                "target": "/r5/ValueSet/$expand",
                "status": 200,
                "request_headers": [
                    ["Accept", "text/xml"],
                    ["Content-Type", "text/xml; charset=utf-8"],
                ],
                "response_headers": [["Content-Type", "application/fhir+xml"]],
            },
            {
                "msec": "1700000005.000",
                "duration_ms": 50,
                "request_id": "req-html-get",
                "method": "GET",
                "target": "/r4/CodeSystem/$lookup?system=http://loinc.org&code=LP248770-2",
                "status": 200,
                "sent_http_content_type": "text/html; charset=utf-8",
                "request_headers": [
                    ["Accept", "text/html,application/xhtml+xml,*/*;q=0.8"],
                    ["User-Agent", browser_ua],
                ],
                "response_headers": [],
            },
            {
                "msec": "1700000006.000",
                "duration_ms": 5,
                "request_id": "req-no-accept",
                "method": "GET",
                "target": "/r4/metadata",
                "status": 200,
                "sent_http_content_type": "application/fhir+json",
                "request_headers": [["User-Agent", "curl/8.5.0"]],
                "response_headers": [],
            },
            {
                "msec": "1700000007.000",
                "duration_ms": 5,
                "request_id": "req-bin-post",
                "method": "POST",
                "target": "/r4/CodeSystem/$validate-code",
                "status": 415,
                "request_headers": [["Content-Type", "application/octet-stream"]],
                "response_headers": [],
            },
            {
                "msec": "1700000008.000",
                "duration_ms": 5,
                "request_id": "req-enc-post",
                "method": "POST",
                "target": "/r4/CodeSystem/$validate-code",
                "status": 200,
                "request_headers": [
                    ["Content-Type", "application/fhir+json"],
                    ["Content-Encoding", "gzip"],
                ],
                "response_headers": [],
            },
            {
                "msec": "1700000009.000",
                "duration_ms": 5,
                "request_id": "req-missing-body",
                "method": "POST",
                "target": "/r4/CodeSystem/$validate-code",
                "status": 200,
                "request_headers": [["Content-Type", "application/fhir+json"]],
                "response_headers": [],
            },
        ]
        (root / "capture-00000001.jsonl").write_text(
            "\n".join(json.dumps(r) for r in captures) + "\n"
        )
        return xml_body, browser_ua

    def test_index_preserves_headers_and_xml_posts(self):
        with tempfile.TemporaryDirectory() as td:
            cap = Path(td) / "capture"
            db_path = Path(td) / "index.db"
            _, browser_ua = self._make_capture(cap)
            recording.index(cap, db_path)

            c = sqlite3.connect(db_path)
            c.row_factory = sqlite3.Row
            rows = {r["id"]: dict(r) for r in c.execute("select * from calls")}
            c.close()

            self.assertEqual(rows["req-json-post"]["kind"], "call")
            self.assertEqual(
                rows["req-json-post"]["accept"],
                "application/fhir+json; fhirVersion=4.0",
            )
            self.assertEqual(
                rows["req-json-post"]["ua"], "fhir/publisher fhir-core/7.0.10"
            )
            self.assertEqual(
                rows["req-json-post"]["resp_ctype"], "application/fhir+json; charset=utf-8"
            )

            for rid in ("req-xml-post", "req-app-xml", "req-text-xml"):
                self.assertEqual(rows[rid]["kind"], "call", rid)
            self.assertEqual(rows["req-xml-post"]["accept"], "application/fhir+xml")
            self.assertEqual(
                rows["req-xml-post"]["ctype"], "application/fhir+xml; charset=utf-8"
            )
            self.assertEqual(
                rows["req-text-xml"]["resp_ctype"], "application/fhir+xml"
            )

            self.assertEqual(rows["req-html-get"]["kind"], "call")
            self.assertEqual(
                rows["req-html-get"]["accept"],
                "text/html,application/xhtml+xml,*/*;q=0.8",
            )
            self.assertEqual(rows["req-html-get"]["ua"], browser_ua)
            self.assertEqual(
                rows["req-html-get"]["resp_ctype"], "text/html; charset=utf-8"
            )
            self.assertIsNone(rows["req-no-accept"]["accept"])

            for rid in ("req-bin-post", "req-enc-post", "req-missing-body"):
                self.assertEqual(rows[rid]["kind"], "missing", rid)

    def test_xml_post_in_prepare_call(self):
        xml_body = b'<Parameters xmlns="http://hl7.org/fhir"/>'
        row = dict(
            sid="sess1",
            kind="call",
            method="POST",
            path="/r4/CodeSystem/$validate-code",
            sha="deadbeef",
            st=200,
            ctype="application/fhir+xml; charset=utf-8",
        )
        with patch("scenarios.raw", return_value=xml_body):
            for mode in ("session", "bare", "full"):
                m, p, b, added = prepare_call(row, None, mode, {}, [False])
                self.assertEqual((m, p, b, added), ("POST", row["path"], xml_body, 0))
            with self.assertRaises(XmlFullUnsupported):
                prepare_call(
                    row,
                    None,
                    "full",
                    {("ValueSet", "urn:a", "1"): self.resource},
                    [False],
                )
            start_row = dict(row, kind="start")
            with self.assertRaises(XmlFullUnsupported):
                prepare_call(start_row, None, "full", {}, [False])

    def test_classify_ua_and_challenged_detection(self):
        self.assertEqual(
            classify_ua("fhir/publisher fhir-core/7.0.10"), "fhir_client"
        )
        self.assertEqual(classify_ua("hapi-fhir-tooling-client"), "fhir_client")
        self.assertEqual(
            classify_ua(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/148.0.0.0 Safari/537.36"
            ),
            "html_browser_ua",
        )
        self.assertEqual(classify_ua("okhttp/5.3.2"), "other")
        self.assertEqual(classify_ua("offline-traffic-replay"), "other")
        self.assertEqual(classify_ua(None), "other")

        challenge_html = (
            b"<!DOCTYPE html><html><head><title>Checking your browser\xe2\x80\xa6</title>"
            b'</head><body><script>var verifyPath="/_html-challenge/verify";</script></body></html>'
        )
        normal_html = b"<!DOCTYPE html><html><head><title>LOINC</title></head><body>OK</body></html>"
        self.assertTrue(
            is_challenged_response("text/html; charset=utf-8", challenge_html)
        )
        self.assertFalse(
            is_challenged_response("text/html; charset=utf-8", normal_html)
        )
        self.assertFalse(
            is_challenged_response("application/fhir+json", challenge_html)
        )

    def test_faithful_default_force_json_cookie_and_legacy_index(self):
        received = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def _handle(self):
                length = int(self.headers.get("Content-Length", "0"))
                body = self.rfile.read(length) if length else b""
                received.append(
                    {
                        "method": self.command,
                        "path": self.path,
                        "accept": self.headers.get("Accept"),
                        "ctype": self.headers.get("Content-Type"),
                        "ua": self.headers.get("User-Agent"),
                        "cookie": self.headers.get("Cookie"),
                        "body": body,
                    }
                )
                acc = (self.headers.get("Accept") or "").lower()
                if "text/html" in acc:
                    self.send_response(200)
                    self.send_header("Content-Type", "text/html; charset=utf-8")
                    self.send_header("X-Robots-Tag", "noindex, nofollow")
                    if self.headers.get("Cookie") == "fhirsmith_html_clearance=valid":
                        payload = b"<html><title>LOINC LP248770-2</title></html>"
                    else:
                        payload = (
                            b"<html><title>Checking your browser</title>"
                            b"<script>/_html-challenge/verify</script></html>"
                        )
                    self.send_header("Content-Length", str(len(payload)))
                    self.end_headers()
                    self.wfile.write(payload)
                elif "xml" in acc:
                    payload = b'<Parameters xmlns="http://hl7.org/fhir"/>'
                    self.send_response(200)
                    self.send_header(
                        "Content-Type", "application/fhir+xml; charset=utf-8"
                    )
                    self.send_header("Content-Length", str(len(payload)))
                    self.end_headers()
                    self.wfile.write(payload)
                else:
                    payload = b'{"resourceType":"Parameters"}'
                    self.send_response(200)
                    self.send_header(
                        "Content-Type", "application/fhir+json; charset=utf-8"
                    )
                    self.send_header("Content-Length", str(len(payload)))
                    self.end_headers()
                    self.wfile.write(payload)

            do_GET = _handle
            do_POST = _handle

        srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        port = srv.server_address[1]
        t = threading.Thread(target=srv.serve_forever, daemon=True)
        t.start()
        try:
            with tempfile.TemporaryDirectory() as td:
                root = Path(td)
                cap = root / "capture"
                db_path = root / "index.db"
                xml_body, browser_ua = self._make_capture(cap)
                recording.index(cap, db_path)

                c = sqlite3.connect(db_path)
                c.row_factory = sqlite3.Row
                r4_seqs = [
                    r["seq"]
                    for r in c.execute(
                        "select seq from calls where rel='r4' and kind='call' order by seq"
                    )
                ]
                c.close()
                groups = [(None, s) for s in r4_seqs]

                # 1. Default faithful replay (no cookie -> HTML challenged, XML preserved, no-Accept omitted)
                args = Namespace(
                    index=db_path,
                    release="r4",
                    limit=-1,
                    timeout=10,
                    max_bytes=1024 * 1024,
                    clients=1,
                    force_json=False,
                    cookie=None,
                )
                out1 = root / "faithful"
                out1.mkdir()
                play(args, groups, port, "bare", out1 / "run")
                recs1 = [
                    json.loads(line)
                    for line in (out1 / "run-0.jsonl").read_text().splitlines()
                ]
                by_rid = {r["rid"]: r for r in recs1}
                self.assertEqual(
                    by_rid["req-html-get"]["accept"],
                    "text/html,application/xhtml+xml,*/*;q=0.8",
                )
                self.assertEqual(by_rid["req-html-get"]["ua_kind"], "html_browser_ua")
                self.assertEqual(
                    by_rid["req-html-get"]["resp_ctype"], "text/html; charset=utf-8"
                )
                self.assertTrue(by_rid["req-html-get"]["challenged"])
                self.assertEqual(
                    by_rid["req-html-get"]["x_robots_tag"], "noindex, nofollow"
                )
                self.assertEqual(
                    by_rid["req-xml-post"]["accept"], "application/fhir+xml"
                )
                self.assertEqual(
                    by_rid["req-xml-post"]["req_ctype"],
                    "application/fhir+xml; charset=utf-8",
                )
                self.assertEqual(
                    by_rid["req-xml-post"]["resp_ctype"],
                    "application/fhir+xml; charset=utf-8",
                )
                self.assertFalse(by_rid["req-xml-post"]["challenged"])
                self.assertIsNone(by_rid["req-no-accept"]["accept"])

                req_by_path = {(r["method"], r["path"], r["ctype"]): r for r in received}
                xml_req = req_by_path[
                    (
                        "POST",
                        "/r4/CodeSystem/$validate-code",
                        "application/fhir+xml; charset=utf-8",
                    )
                ]
                self.assertEqual(xml_req["body"], xml_body)
                self.assertEqual(xml_req["accept"], "application/fhir+xml")
                html_req = next(r for r in received if "$lookup" in r["path"])
                self.assertEqual(html_req["ua"], browser_ua)
                no_acc_req = next(r for r in received if r["path"] == "/r4/metadata")
                self.assertIsNone(no_acc_req["accept"])

                # 2. Faithful replay with clearance --cookie -> HTML not challenged
                received.clear()
                args_cookie = Namespace(**vars(args))
                args_cookie.cookie = "fhirsmith_html_clearance=valid"
                out2 = root / "cookie"
                out2.mkdir()
                play(args_cookie, groups, port, "bare", out2 / "run")
                recs2 = {
                    r["rid"]: r
                    for r in (
                        json.loads(line)
                        for line in (out2 / "run-0.jsonl").read_text().splitlines()
                    )
                }
                self.assertFalse(recs2["req-html-get"]["challenged"])
                self.assertEqual(
                    recs2["req-html-get"]["x_robots_tag"], "noindex, nofollow"
                )

                # 3. Opt-in --force-json -> forces Accept: application/fhir+json + generic UA
                received.clear()
                args_json = Namespace(**vars(args))
                args_json.force_json = True
                out3 = root / "force-json"
                out3.mkdir()
                play(args_json, groups, port, "bare", out3 / "run")
                for req in received:
                    self.assertEqual(req["accept"], "application/fhir+json")
                    self.assertEqual(req["ua"], "offline-traffic-replay")

                # 4. Backwards compatibility with older index lacking accept/ua/resp_ctype
                received.clear()
                old_db = root / "legacy.db"
                oc = sqlite3.connect(old_db)
                oc.executescript("""
                create table calls(seq integer primary key,id text,rel text,sid text,kind text,method text,path text,
                    st integer,started integer,finished integer,sha text,n integer,lang text,ctype text);
                create table meta(root text);
                """)
                oc.execute("insert into meta values(?)", (str(cap),))
                oc.execute(
                    "insert into calls values(1,'legacy-1','r4',NULL,'call','GET','/r4/metadata',200,1,2,NULL,0,NULL,NULL)"
                )
                oc.commit()
                oc.close()
                args_old = Namespace(**vars(args))
                args_old.index = old_db
                out4 = root / "legacy"
                out4.mkdir()
                play(args_old, [(None, 1)], port, "bare", out4 / "run")
                self.assertEqual(len(received), 1)
                self.assertEqual(received[0]["accept"], "application/fhir+json")
                self.assertEqual(received[0]["ua"], "offline-traffic-replay")
        finally:
            srv.shutdown()
            srv.server_close()

    def test_seqs_file_loading_and_planning(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cap = root / "capture"
            db_path = root / "index.db"
            self._make_capture(cap)
            recording.index(cap, db_path)

            c = sqlite3.connect(db_path)
            c.row_factory = sqlite3.Row
            rows = {r["id"]: r["seq"] for r in c.execute("select id, seq from calls")}
            c.close()

            s1 = root / "manifest_seqs.json"
            s1.write_text(json.dumps({"seqs": [rows["req-json-post"], rows["req-text-xml"]]}))
            self.assertEqual(
                load_seqs_file(s1), [rows["req-json-post"], rows["req-text-xml"]]
            )

            s2 = root / "manifest_items.json"
            s2.write_text(
                json.dumps({"items": [{"seq": rows["req-html-get"], "stratum": "html"}]})
            )
            self.assertEqual(load_seqs_file(s2), [rows["req-html-get"]])

            s3 = root / "seqs.txt"
            s3.write_text(f"# comment\n{rows['req-xml-post']}\n\n{rows['req-html-get']} # inline\n")
            self.assertEqual(
                load_seqs_file(s3), [rows["req-xml-post"], rows["req-html-get"]]
            )

            # Release filtering: req-json-post is r4, req-text-xml is r5
            self.assertEqual(
                plan_seqs(db_path, load_seqs_file(s1), rel="r4"),
                [(None, rows["req-json-post"])],
            )
            self.assertEqual(
                plan_seqs(db_path, load_seqs_file(s1), rel="r5"),
                [(None, rows["req-text-xml"])],
            )
            self.assertEqual(
                plan_seqs(db_path, load_seqs_file(s1), rel=None),
                [(None, rows["req-json-post"]), (None, rows["req-text-xml"])],
            )

            # Reject missing-kind seq
            with self.assertRaises(ValueError):
                plan_seqs(db_path, [rows["req-bin-post"]], rel="r4")

    def test_build_headers_helpers(self):
        row = {
            "method": "POST",
            "ctype": "application/fhir+xml",
            "accept": None,
            "ua": None,
            "lang": "en-US",
        }
        h = build_headers(row, "POST", has_accept_col=True, has_ua_col=True)
        self.assertNotIn("Accept", h)
        self.assertEqual(h["User-Agent"], "offline-traffic-replay")
        self.assertEqual(h["Content-Type"], "application/fhir+xml")
        self.assertEqual(h["Accept-Language"], "en-US")

        h_old = build_headers(row, "POST", has_accept_col=False, has_ua_col=False)
        self.assertEqual(h_old["Accept"], "application/fhir+json")
