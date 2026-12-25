from contextlib import closing
import copy
import gzip
import json
import sqlite3
import tempfile
from pathlib import Path
import unittest

from adjudicate_tx_benchmark import FIXTURE, judge
from report_tx_benchmark import adjudication_report, attribute_timing
from tx_benchmark_sources import INTERNATIONAL, SCT, digest, file_hash, source_inventory


class Mutations(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with gzip.open(FIXTURE, "rt") as f:
            cls.fixture = json.load(f)

    def negative(self, case):
        for fact in self.fixture["families"][case]["inputs"].values():
            if "negative_input" in fact:
                return fact["negative_input"], fact
        self.fail("Missing negative source control")

    def test_exact_empty_and_unexpected_positive(self):
        for case in ("EX02", "EX04", "EX05"):
            with self.subTest(case=case):
                entry, fact = self.negative(case)
                body = {
                    "resourceType": "ValueSet",
                    "expansion": {
                        "total": 0,
                        "parameter": [
                            {
                                "name": "used-codesystem",
                                "valueUri": fact["system"] + "|" + fact["version"],
                            }
                        ],
                    },
                }

                class Source:
                    codes = {}

                    def members(self, _entry):
                        return set()

                def grade(response, status=200, bound=True):
                    return judge(case, entry, status, response, fact, Source(), bound)

                self.assertTrue(grade(body)["source_supported_raw_negative"])
                self.assertEqual(grade(body, 404)["verdict"], "fail")
                self.assertEqual(grade(body, bound=False)["verdict"], "unverified")
                altered = copy.deepcopy(body)
                altered["expansion"]["contains"] = [
                    {"system": fact["system"], "code": "forgery"}
                ]
                self.assertEqual(grade(altered)["verdict"], "fail")
                altered = copy.deepcopy(body)
                altered["expansion"]["parameter"][0]["valueUri"] += "-different-edition"
                self.assertEqual(grade(altered)["verdict"], "fail")
                altered = copy.deepcopy(body)
                altered["expansion"]["total"] = 1
                self.assertEqual(grade(altered)["verdict"], "fail")
                changed = {**entry, "count": 9999999}
                self.assertNotIn(
                    digest(changed), self.fixture["families"][case]["inputs"]
                )

    def test_false_negative_and_wrong_member(self):
        class Source:
            codes = {"member": 1, "other": 2}

            def members(self, _entry):
                return {1}

        fact = {"system": SCT, "version": INTERNATIONAL, "total": 1}
        exp = {
            "resourceType": "ValueSet",
            "expansion": {
                "total": 1,
                "contains": [{"system": SCT, "code": "member"}],
                "parameter": [
                    {"name": "used-codesystem", "valueUri": SCT + "|" + INTERNATIONAL}
                ],
            },
        }
        grade = lambda body: judge("EX05", {"count": 10}, 200, body, fact, Source())
        self.assertEqual(grade(exp)["verdict"], "pass")
        wrong = copy.deepcopy(exp)
        wrong["expansion"]["contains"][0]["code"] = "other"
        self.assertEqual(grade(wrong)["verdict"], "fail")
        exp["expansion"]["contains"] = []
        exp["expansion"]["total"] = 0
        self.assertEqual(grade(exp)["verdict"], "fail")

    def test_map_decision_target_equivalence_and_status(self):
        for case in ("CM01", "CM02"):
            fact = next(
                f
                for f in self.fixture["families"][case]["inputs"].values()
                if f["result"] and len(f["targets"]) == 1
            )
            system, code, equivalence = fact["targets"][0]
            body = {
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "result", "valueBoolean": True},
                    {
                        "name": "match",
                        "part": [
                            {"name": "equivalence", "valueCode": equivalence},
                            {
                                "name": "concept",
                                "valueCoding": {"system": system, "code": code},
                            },
                        ],
                    },
                ],
            }
            if case == "CM01":
                body["parameter"][1]["part"][1]["valueCoding"][
                    "version"
                ] = INTERNATIONAL
            grade = lambda x, status=200: judge(case, {}, status, x, fact)
            self.assertEqual(grade(body)["verdict"], "pass")
            self.assertEqual(grade(body, 500)["verdict"], "fail")
            if case == "CM01":
                altered = copy.deepcopy(body)
                altered["parameter"][1]["part"][1]["valueCoding"]["version"] = "wrong"
                self.assertEqual(grade(altered)["verdict"], "fail")
            for key, value in [("system", "urn:other"), ("code", "wrong")]:
                altered = copy.deepcopy(body)
                altered["parameter"][1]["part"][1]["valueCoding"][key] = value
                self.assertEqual(grade(altered)["verdict"], "fail")
            altered = copy.deepcopy(body)
            altered["parameter"].append(body["parameter"][1])
            self.assertEqual(grade(altered)["verdict"], "fail")
            altered = copy.deepcopy(body)
            altered["parameter"][1]["part"][0]["valueCode"] = "wider"
            self.assertEqual(grade(altered)["verdict"], "fail")
            altered = copy.deepcopy(body)
            altered["parameter"][0]["valueBoolean"] = False
            self.assertEqual(grade(altered)["verdict"], "fail")
            altered = copy.deepcopy(body)
            altered["parameter"].append({"name": "result", "valueBoolean": False})
            self.assertEqual(grade(altered)["verdict"], "fail")

    def test_authored_unmatched_is_distinct_from_missing_mapping(self):
        for case in ("CM01", "CM02"):
            entry, fact = self.negative(case)
            params = [{"name": "result", "valueBoolean": False}]
            if case == "CM02":
                params.append(
                    {
                        "name": "match",
                        "part": [{"name": "equivalence", "valueCode": "unmatched"}],
                    }
                )
            body = {"resourceType": "Parameters", "parameter": params}
            self.assertTrue(
                judge(case, entry, 200, body, fact)["source_supported_raw_negative"]
            )
            body["parameter"][0]["valueBoolean"] = True
            self.assertEqual(judge(case, entry, 200, body, fact)["verdict"], "fail")
            self.assertEqual(
                judge(case, entry, 200, body, None)["verdict"], "unverified"
            )
            if case == "CM02":
                self.assertEqual(
                    judge(
                        case,
                        entry,
                        200,
                        {
                            "resourceType": "Parameters",
                            "parameter": [{"name": "result", "valueBoolean": False}],
                        },
                        fact,
                    )["verdict"],
                    "fail",
                )

    def test_edition_bytes_unindexed_shadows_and_resolution_options_bind_sources(
        self,
    ):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            with closing(sqlite3.connect(root / "edition.db")) as db:
                db.execute("create table code_system (uri text,version text,served integer)")
                db.execute("insert into code_system values ('urn:test','v1',1)")
                db.commit()
            package = root / "pkg"
            package.mkdir()
            (package / "package.json").write_text('{"name":"p","version":"1"}')
            (package / ".index.json").write_text('{"files":[]}')
            manifest = root / "manifest.json"
            cfg = {"editions": ["edition.db"], "resources": ["pkg"]}
            manifest.write_text(json.dumps(cfg))
            pools = {"EX04": [], "CM02": []}
            identity = lambda: source_inventory(manifest, pools)[0]
            original = identity()
            edition = (root / "edition.db").read_bytes()
            with closing(sqlite3.connect(root / "edition.db")) as db:
                db.execute("create table meta (key text, value text)")
                db.commit()
            self.assertNotEqual(identity(), original)
            (root / "edition.db").write_bytes(edition)
            self.assertEqual(identity(), original)
            shadow = package / "CodeSystem-override.json"
            shadow.write_text('{"resourceType":"CodeSystem"}')
            self.assertNotEqual(identity(), original)
            shadow.unlink()
            for key, value in (
                ("default_code_system_versions", {"urn:test": "other"}),
                ("global_supplements", ["urn:sup"]),
            ):
                manifest.write_text(json.dumps({**cfg, key: value}))
                self.assertNotEqual(identity(), original)

    def test_empty_or_misattributed_ledger_never_certifies_timing(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "audit.json"
            path.write_text(
                json.dumps(
                    {
                        "format": 1,
                        "fixture_sha256": file_hash(FIXTURE),
                        "upstream": self.fixture["upstream"],
                        "source_binding": "verified local launch",
                        "candidate_sha256": "a" * 64,
                        "records": [],
                    }
                )
            )
            report = adjudication_report(path)
            self.assertEqual(report["status"], "unverified")
            self.assertEqual(
                sum(d["missing"] for d in report["families"].values()), 1984
            )
            attribute_timing(report, {"binary_sha256": "b" * 64})
            self.assertEqual(
                report["timing_attribution"]["original matrix"],
                "unverified for this timing executable",
            )


if __name__ == "__main__":
    unittest.main()
