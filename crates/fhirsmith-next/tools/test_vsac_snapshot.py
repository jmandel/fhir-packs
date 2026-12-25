"""Snapshots of a loopback mock VSAC: full, incremental by _lastUpdated, resumable, atomic."""

import contextlib
import io
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from vsac_mock import MockVSAC
import vsac_snapshot

A = "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.999.1"
B = "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.999.2"
C = "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.999.3"


def vs(url, version, updated="2026-01-01T00:00:00.000-05:00", codes=("a",)):
    # fabricated content: no licensed terminology
    return {
        "resourceType": "ValueSet",
        "id": url.rsplit("/", 1)[1] + "-" + version,
        "meta": {"versionId": "1", "lastUpdated": updated},
        "url": url,
        "version": version,
        "status": "active",
        "compose": {
            "include": [
                {"system": "urn:test:system", "version": "2026", "concept": [{"code": c} for c in codes]}
            ]
        },
    }


class SnapshotTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "vsac"
        self.mock = MockVSAC(
            [vs(A, "20240101"), vs(A, "20250101"), vs(B, "20250601"), vs(C, "20230101")]
        )
        server, self.base = self.mock.serve()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.enterContext(patch.dict(os.environ, {"VSAC_API_KEY": "test-key"}))
        self.enterContext(patch("vsac_source.time.sleep"))

    def run_tool(self, *extra):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = vsac_snapshot.main(["--root", str(self.root), "--base-url", self.base, *extra])
        self.log = err.getvalue()
        return code, (json.loads(out.getvalue()) if code == 0 else None)

    def held(self, directory):
        return {
            key: json.loads(path.read_text())
            for key, path in vsac_snapshot.snapshot_resources(directory).items()
        }

    def test_full_snapshot_holds_every_version_without_pins(self):
        code, receipt = self.run_tool()
        self.assertEqual(code, 0, self.log)
        latest = self.root / "latest"
        self.assertEqual(latest.resolve(), Path(receipt["snapshot"]))
        held = self.held(latest)
        self.assertEqual(
            sorted(held), [(A, "20240101"), (A, "20250101"), (B, "20250601"), (C, "20230101")]
        )
        # JS serves VSAC value sets with no code system version in the compose
        self.assertNotIn("version", held[(A, "20250101")]["compose"]["include"][0])
        self.assertEqual(held[(A, "20250101")]["id"], "2.16.840.1.999.1-20250101")
        snapshot = vsac_snapshot.read_snapshot(latest)
        self.assertEqual((snapshot["canonicals"], snapshot["versions"], snapshot["new"]), (3, 4, 4))
        self.assertEqual(snapshot["watermark"], self.mock.now)
        self.assertFalse((self.root / "work").exists())
        # one listing page and one history search per URL
        self.assertEqual(len(self.mock.requests), 4)

    def test_refresh_reads_only_new_or_changed_urls_into_a_new_snapshot(self):
        self.run_tool()
        first = (self.root / "latest").resolve()
        self.mock.requests.clear()
        self.mock.put(vs(B, "20261101", updated="2026-11-25T13:00:00.000-05:00"))  # new current version
        self.mock.put(vs(C, "20230101", updated="2026-11-25T14:00:00.000-05:00", codes=("a", "b")))  # changed
        self.mock.now = "2026-11-26T00:00:00.000-05:00"
        code, receipt = self.run_tool()
        self.assertEqual(code, 0, self.log)
        second = (self.root / "latest").resolve()
        self.assertNotEqual(first, second)
        self.assertTrue(first.is_dir())  # the previous snapshot is left as it was
        self.assertEqual(len(self.held(first)), 4)
        held = self.held(second)
        self.assertEqual(len(held), 5)
        self.assertEqual(len(held[(C, "20230101")]["compose"]["include"][0]["concept"]), 2)
        self.assertEqual((receipt["new"], receipt["updated"], receipt["base"]), (1, 1, first.name))
        self.assertEqual(receipt["watermark"], "2026-11-26T00:00:00.000-05:00")
        histories = [r for r in self.mock.requests if "url=" in r]
        self.assertEqual(sorted(h.rsplit(".", 1)[1] for h in histories), ["2", "3"])
        self.assertTrue(any("_lastUpdated=ge2026-11-25T12" in r for r in self.mock.requests))

    def test_refresh_with_nothing_new_publishes_nothing(self):
        self.run_tool()
        first = (self.root / "latest").resolve()
        code, receipt = self.run_tool()
        self.assertEqual((code, receipt["changed"]), (0, False))
        self.assertEqual((self.root / "latest").resolve(), first)
        self.assertEqual(len(list((self.root / "snapshots").iterdir())), 1)

    def test_a_failing_url_publishes_nothing_and_the_rerun_resumes(self):
        self.mock.fail("/fhir/ValueSet?url=" + B.replace(":", "%3A").replace("/", "%2F"), 500, times=6)
        code, _ = self.run_tool()
        self.assertEqual(code, 2)
        self.assertIn("1 URLs could not be read", self.log)
        self.assertFalse((self.root / "latest").exists())
        self.assertEqual([p.name for p in (self.root / "snapshots").glob("*")], [])
        self.mock.requests.clear()
        code, receipt = self.run_tool()
        self.assertEqual(code, 0, self.log)
        self.assertIn("resuming: 2 of 3 URLs already read", self.log)
        self.assertEqual(len(self.mock.requests), 1)  # only B, no new listing
        self.assertEqual(receipt["versions"], 4)

    def test_allow_failures_keeps_the_previous_versions_and_watermark(self):
        self.run_tool()
        self.mock.put(vs(B, "20261101", updated="2026-11-25T13:00:00.000-05:00"))
        self.mock.put(vs(A, "20261102", updated="2026-11-25T13:00:00.000-05:00"))
        self.mock.now = "2026-11-26T00:00:00.000-05:00"
        self.mock.fail("/fhir/ValueSet?url=" + B.replace(":", "%3A").replace("/", "%2F"), 500, times=6)
        code, receipt = self.run_tool("--allow-failures")
        self.assertEqual(code, 0, self.log)
        self.assertEqual(receipt["failed_urls"], [B])
        self.assertEqual(receipt["watermark"], "2026-11-25T12:00:00.000-05:00")
        held = self.held(self.root / "latest")
        self.assertIn((A, "20261102"), held)
        self.assertIn((B, "20250601"), held)
        self.assertNotIn((B, "20261101"), held)

    def test_allow_failures_with_every_read_failing_publishes_nothing(self):
        self.run_tool()
        first = (self.root / "latest").resolve()
        watermark = vsac_snapshot.read_snapshot(first)["watermark"]
        # B has a new version (the listing finds it), C changed in place (the _lastUpdated
        # scan finds it); both fail, so the package would be the one latest has
        self.mock.put(vs(B, "20261101", updated="2026-11-25T13:00:00.000-05:00"))
        self.mock.put(vs(C, "20230101", updated="2026-11-25T14:00:00.000-05:00", codes=("a", "b")))
        self.mock.now = "2026-11-26T00:00:00.000-05:00"
        for url in (B, C):
            self.mock.fail("/fhir/ValueSet?url=" + url.replace(":", "%3A").replace("/", "%2F"), 500, times=6)
        code, out = self.run_tool("--allow-failures")
        self.assertEqual(code, 0, self.log)
        self.assertEqual((out["changed"], out["read_urls"], out["failed_urls"]), (False, 0, [B, C]))
        self.assertIn("nothing to publish", self.log)
        self.assertEqual((self.root / "latest").resolve(), first)
        self.assertEqual([p.name for p in (self.root / "snapshots").iterdir()], [first.name])
        self.assertFalse((self.root / "work").exists())
        self.assertEqual(vsac_snapshot.read_snapshot(first)["watermark"], watermark)
        # the next run reads both again, from latest's watermark, and publishes them
        self.mock.requests.clear()
        code, receipt = self.run_tool()
        self.assertEqual(code, 0, self.log)
        self.assertTrue(any("_lastUpdated=ge" + watermark[:13] in r for r in self.mock.requests))
        self.assertEqual((receipt["new"], receipt["updated"], receipt["failed_urls"]), (1, 1, []))
        self.assertEqual(receipt["base"], first.name)
        self.assertEqual(receipt["watermark"], "2026-11-26T00:00:00.000-05:00")
        held = self.held(self.root / "latest")
        self.assertIn((B, "20261101"), held)
        self.assertEqual(len(held[(C, "20230101")]["compose"]["include"][0]["concept"]), 2)

    def test_a_transient_error_is_retried(self):
        self.mock.fail("/fhir/ValueSet?_offset", 503, times=1)
        code, receipt = self.run_tool()
        self.assertEqual(code, 0, self.log)
        self.assertEqual(receipt["versions"], 4)

    def test_a_damaged_snapshot_is_never_a_base(self):
        self.run_tool()
        package = (self.root / "latest" / "package").resolve()
        victim = next(package.glob("ValueSet-*.json"))
        victim.write_text(victim.read_text().replace("active", "retired"))
        code, _ = self.run_tool()
        self.assertEqual(code, 1)
        self.assertIn("does not match snapshot.json", self.log)

    def test_a_refused_credential_is_reported_without_the_key(self):
        with patch.dict(os.environ, {"VSAC_API_KEY": "wrong-key"}):
            code, _ = self.run_tool()
        self.assertEqual(code, 1)
        self.assertIn("401", self.log)
        self.assertNotIn("wrong-key", self.log)

    def test_a_seed_from_a_fhirsmith_mirror_then_refreshes_only_what_it_lacks(self):
        import sqlite3
        from contextlib import closing

        mirror = self.root.parent / "vsac-valuesets.db"
        with closing(sqlite3.connect(mirror)) as db:
            db.execute("CREATE TABLE valuesets (id TEXT PRIMARY KEY, url TEXT, version TEXT, content TEXT)")
            db.execute("CREATE TABLE vsac_settings (key TEXT PRIMARY KEY, value TEXT)")
            for r in self.mock.current()[:2] + [vs(A, "20240101")]:
                db.execute("INSERT INTO valuesets VALUES (?, ?, ?, ?)", (r["id"], r["url"], r["version"], json.dumps(r)))
            db.execute("INSERT INTO vsac_settings VALUES ('vsac_last_updated_date', '2026-11-25T12:00:00.000-05:00')")
            db.commit()
        code, receipt = self.run_tool("--seed", str(mirror))
        self.assertEqual(code, 0, self.log)
        self.assertEqual((receipt["versions"], receipt["watermark"]), (3, "2026-11-25T12:00:00.000-05:00"))
        self.assertEqual(self.mock.requests, [])  # no network
        code, receipt = self.run_tool()
        self.assertEqual(code, 0, self.log)
        # the listing names C, which the mirror lacked: only C's history is read
        self.assertEqual([r for r in self.mock.requests if "url=" in r][0].rsplit(".", 1)[1], "3")
        self.assertEqual(receipt["versions"], 4)

    def test_selected_canonicals_and_a_capped_listing(self):
        code, receipt = self.run_tool("--canonical", C)
        self.assertEqual(code, 0, self.log)
        self.assertEqual(sorted(self.held(self.root / "latest")), [(C, "20230101")])
        code, receipt = self.run_tool("--limit", "2", "--full")
        self.assertEqual(code, 0, self.log)
        self.assertEqual(receipt["canonicals"], 2)


if __name__ == "__main__":
    unittest.main()
