import concurrent.futures
from contextlib import closing
from copy import deepcopy
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import unittest

from import_vsac import publish, sqlite_valuesets, with_api_codesystems


def example(url="http://example.org/v", version="20260101"):
    return {
        "resourceType": "ValueSet",
        "id": "one",
        "url": url,
        "version": version,
        "status": "active",
        "compose": {
            "include": [{"system": "urn:test", "version": "first"}],
            "exclude": [{"system": "urn:test", "version": "second"}],
        },
    }


class PackageTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def test_mixed_package_tracks_pins_and_partial_contents(self):
        vs = example(url="urn:test", version="first")
        cs = {
            "resourceType": "CodeSystem",
            "id": "system",
            "status": "active",
            "url": "urn:test",
            "version": "first",
            "content": "fragment",
            "count": 1000,
            "concept": [{"code": "a", "concept": [{"code": "b"}]}],
        }
        receipt = publish([cs, vs, cs], self.root, canonicals=["urn:test"])
        index = Path(receipt["resource"]["path"]) / "package" / ".index.json"
        files = json.loads(index.read_text())["files"]
        self.assertEqual(
            [row["resourceType"] for row in files], ["CodeSystem", "ValueSet"]
        )
        self.assertEqual(
            json.loads((index.parent / files[0]["filename"]).read_text()), cs
        )
        self.assertEqual((receipt["canonicals"], receipt["versions"]), (1, 1))
        self.assertEqual(
            receipt["code_system_editions"],
            [
                {
                    "url": "urn:test",
                    "version": "first",
                    "content": "fragment",
                    "returned_concepts": 2,
                }
            ],
        )
        self.assertEqual(
            receipt["referenced_code_systems"],
            [
                {"url": "urn:test", "version": "first", "packaged_editions": ["first"]},
                {"url": "urn:test", "version": "second", "packaged_editions": []},
            ],
        )
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            publish([vs, {**cs, "content": "complete"}], self.root)
        self.assertEqual(len(list(self.root.iterdir())), 1)

    def test_dependency_selection_and_required_editions(self):
        editions = [
            {"resourceType": "CodeSystem", "url": url, "version": version}
            for url, version in [("urn:test", "first"), ("urn:other", "2026")]
        ]
        calls = []

        class Source:
            def catalog(self):
                return iter(editions)

            def fetch(self, url, version):
                calls.append((url, version))
                return next(
                    (
                        r
                        for r in editions
                        if r["url"] == url and (not version or r["version"] == version)
                    ),
                    None,
                )

        vs = example()
        self.assertEqual(
            list(with_api_codesystems([vs], Source(), ["urn:test|first"], True)),
            [vs, editions[1], editions[0]],
        )
        self.assertEqual(
            calls,
            [("urn:other", "2026"), ("urn:test", "first"), ("urn:test", "second")],
        )
        calls.clear()
        self.assertEqual(
            list(
                with_api_codesystems(
                    [vs], Source(), ["urn:test|first"], system_versions="server-default"
                )
            ),
            [vs, editions[0]],
        )
        self.assertEqual(calls, [("urn:test", None)])
        with self.assertRaisesRegex(ValueError, "Missing requested CodeSystem"):
            list(with_api_codesystems([vs], Source(), ["urn:test|absent"]))

    def test_versions_deduplication_repeat_concurrent_and_failure(self):
        one, two = example(), example(version="20260501")
        receipt = publish([one, two, one], self.root)
        self.assertEqual((receipt["canonicals"], receipt["versions"]), (1, 2))
        with concurrent.futures.ThreadPoolExecutor(2) as workers:
            repeated = list(
                workers.map(lambda _: publish([two, one], self.root), range(2))
            )
        self.assertEqual(repeated, [receipt, receipt])

        def cut_short():
            yield example(url="urn:new")
            raise OSError("incomplete upstream read")

        with self.assertRaises(OSError):
            publish(cut_short(), self.root)
        with self.assertRaisesRegex(ValueError, "Conflicting"):
            publish([one, {**one, "title": "conflicting edit"}], self.root)
        self.assertEqual(list(self.root.iterdir()), [Path(receipt["resource"]["path"])])

    def test_version_policies_apply_only_to_compose(self):
        one = example()
        original = deepcopy(one)
        authored = publish([one], self.root)
        adapted = publish([one], self.root, "server-default")
        self.assertNotEqual(authored["resource"], adapted["resource"])
        saved = json.loads(
            next(
                (Path(adapted["resource"]["path"]) / "package").glob("ValueSet-*.json")
            ).read_text()
        )
        self.assertEqual(saved["version"], original["version"])
        self.assertEqual(
            saved["compose"],
            {"include": [{"system": "urn:test"}], "exclude": [{"system": "urn:test"}]},
        )
        self.assertEqual(adapted["version_pins_removed"], 2)
        self.assertEqual(one, original)

    def test_mirror_filter_content_identity_and_existing_hashes(self):
        path = self.root / "mirror.sqlite"
        rows = [example(), example(url="urn:second")]
        with closing(sqlite3.connect(path)) as db, db:
            db.execute("create table valuesets(url text, version text, content text)")
            db.executemany(
                "insert into valuesets values (?,?,?)",
                [(r["url"], r["version"], json.dumps(r)) for r in rows],
            )
        selected = [rows[1]["url"]]
        receipt = publish(
            sqlite_valuesets(path, selected),
            self.root / "packages",
            canonicals=selected,
        )
        self.assertEqual(receipt["versions"], 1)
        package = Path(receipt["resource"]["path"]) / "package"
        index = json.loads((package / ".index.json").read_text())
        self.assertEqual(index["index-version"], 2)
        (item,) = index["files"]
        self.assertEqual(json.loads((package / item["filename"]).read_text()), rows[1])
        next(package.glob("ValueSet-*.json")).write_text("{}")
        with self.assertRaisesRegex(ValueError, "different contents"):
            publish([rows[1]], self.root / "packages")
        with self.assertRaisesRegex(ValueError, "Missing requested"):
            publish(
                sqlite_valuesets(path, ["urn:absent"]),
                self.root,
                canonicals=["urn:absent"],
            )
        with closing(sqlite3.connect(path)) as db, db:
            db.execute("update valuesets set version='different'")
        with self.assertRaisesRegex(ValueError, "identity"):
            list(sqlite_valuesets(path, []))
