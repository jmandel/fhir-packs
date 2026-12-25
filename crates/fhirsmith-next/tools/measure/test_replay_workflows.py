import json
import threading
import sqlite3
import unittest
from concurrent.futures import ThreadPoolExecutor

from replay_workflows import (
    EditionIdentities,
    check_response,
    dispatch_schedule,
    now_ms,
    rescore_session,
    run_session,
    summary,
    wire_request,
)

SYSTEM = "urn:colors"


def expansion(codes):
    body = {
        "resourceType": "ValueSet",
        "expansion": {"contains": [{"system": SYSTEM, "code": c} for c in codes]},
    }
    return {"body": body, "error": None, "status": 200}


class WorkflowChecks(unittest.TestCase):
    def test_validation_checks_primary_identity_without_rejecting_alternate_terms(self):
        with EditionIdentities() as source:
            db = sqlite3.connect(":memory:")
            source.databases[SYSTEM] = db
            source.sources[SYSTEM] = {"version": "2"}
            db.executescript("""
                CREATE TABLE concept(id,code,display,active);
                INSERT INTO concept VALUES(1,'red','Red',1),(2,'blue','Blue',1),(3,'old-red','Old red',0);
                CREATE TABLE item(concept_id,kind,use_id,text,active);
                INSERT INTO item VALUES(1,0,NULL,'Rouge',1),(2,0,NULL,'Bleu',1);
            """)

            def check(args, coding="red"):
                params = [{"name": "result", "valueBoolean": True}, *args]
                result = {
                    "status": 200,
                    "error": None,
                    "body": {"resourceType": "Parameters", "parameter": params},
                }
                return check_response("validate", {}, {}, result, {"result": True}, [SYSTEM, coding], source)[
                    0
                ]

            self.assertEqual(check([]), [])
            self.assertEqual(check([{"name": "display", "valueString": "Rouge"}]), [])
            nested = {"name": "equivalent", "valueCoding": {"system": "urn:other", "code": "other-red"}}
            self.assertEqual(check([nested]), [])
            norm = {"name": "normalized-code", "valueCode": "blue"}
            self.assertEqual(check([norm], "red-alias"), [])  # Input is not a source primary.
            self.assertEqual(check([norm], "old-red"), [])  # Historical relationships are out of scope.
            self.assertEqual(check([norm, {"name": "version", "valueString": "1"}]), [])
            self.assertEqual(check([{"name": "normalized-code", "valueCode": "rouge-alias"}]), [])
            self.assertEqual(
                check([norm, {"name": "display", "valueString": "Rouge"}]),
                ["normalized-code identifies another active primary concept"],
            )
            self.assertEqual(
                check([norm, {"name": "display", "valueString": "Bleu"}]),
                [
                    "normalized-code identifies another active primary concept",
                    "display belongs to the substituted concept",
                ],
            )

    def test_rescore_uses_saved_bodies_preserves_timing_and_demands_evidence(self):
        case = {"steps": [{"op": "validate", "coding": [SYSTEM, "red"], "expect": {"result": True}}]}
        row = {
            "ms": 23.4,
            "ok": True,
            "actions": [],
            "events": [
                {
                    "op": "validate",
                    "step": 0,
                    "coding": [SYSTEM, "red"],
                    "http_ms": 10.5,
                    "status": 200,
                    "error": None,
                    "problems": [],
                    "body": {
                        "resourceType": "Parameters",
                        "parameter": [{"name": "result", "valueBoolean": False}],
                    },
                }
            ],
        }
        rescore_session(row, case, None)
        self.assertFalse(row["ok"])
        self.assertEqual(row["ms"], 23.4)
        self.assertEqual(row["events"][0]["http_ms"], 10.5)
        self.assertEqual(row["events"][0]["problems"], ["membership decision"])
        del row["events"][0]["body"]
        with self.assertRaisesRegex(ValueError, "save-bodies"):
            rescore_session(row, case, None)

    def test_named_version_is_sent_as_an_operation_parameter(self):
        for op in ["expand", "validate"]:
            wire = wire_request(op, {"scope_url": "urn:binding|2026"}, {}, [SYSTEM, "B"])
            params = json.loads(wire[2])["parameter"]
            self.assertIn({"name": "url", "valueUri": "urn:binding"}, params)
            self.assertIn({"name": "valueSetVersion", "valueString": "2026"}, params)

    def test_debounce_keeps_pause_and_final_edit(self):
        step = {"filters": ["bl", "blu", "blue", "blu"], "intervals_ms": [60, 200, 40], "debounce_ms": 100}
        self.assertEqual(dispatch_schedule(step), ([0, 60, 260, 300], [(1, 160), (3, 400)]))

    def test_reject_explicit_binding_leaks_and_duplicates(self):
        scope = {
            "scope": {
                "compose": {
                    "include": [{"system": SYSTEM, "concept": [{"code": "B"}, {"code": "R"}]}],
                    "exclude": [{"system": SYSTEM, "concept": [{"code": "R"}]}],
                }
            }
        }
        issues, _ = check_response("expand", scope, {}, expansion(["B", "B", "R", "X"]), {})
        self.assertEqual(set(issues), {"duplicate coding", "out-of-binding coding", "excluded coding"})

    def test_late_match_cannot_satisfy_final_edit_or_unlock_lookup(self):
        issued_final = threading.Event()
        calls = []

        def serve(wire):
            start = now_ms()
            term = next(p["valueString"] for p in json.loads(wire[2])["parameter"] if p["name"] == "filter")
            calls.append(term)
            if term == "bl":
                self.assertTrue(issued_final.wait(2))
            else:
                issued_final.set()
            end = now_ms()
            return dict(expansion(["B"] if term == "bl" else []), start=start, end=end, http_ms=end - start)

        scenario = {
            "id": "late",
            "cohort": "unit",
            "suite": "ehr",
            "kind": "workflow",
            "scope_url": "urn:vs",
            "target": [SYSTEM, "B"],
            "steps": [
                {
                    "op": "typeahead",
                    "filters": ["bl", "red"],
                    "interval_ms": 25,
                    "expect": {"target": True},
                },
                {"op": "select"},
                {"op": "lookup"},
            ],
        }
        with ThreadPoolExecutor(2) as net:
            row = run_session(scenario, 0, serve, net, False)
        self.assertCountEqual(calls, ["bl", "red"])
        self.assertFalse(row["ok"])
        self.assertEqual(row["actions"][-1]["blocked"], "no selected coding")
        self.assertTrue(row["events"][0]["stale"])
        self.assertEqual(summary([row])["target_on_page"], 0)

    def test_no_response_is_not_an_empty_page(self):
        scenario = {
            "id": "missing",
            "cohort": "unit",
            "suite": "agent",
            "kind": "workflow",
            "scope_url": "urn:vs",
            "steps": [
                {"op": "expand", "expect": {"empty": True}},
                {"op": "abstain", "expect": {"empty": True}},
            ],
        }

        def serve(_):
            now = now_ms()
            return {
                "status": 404,
                "error": None,
                "body": {"resourceType": "OperationOutcome"},
                "start": now,
                "end": now,
                "http_ms": 0,
            }

        with ThreadPoolExecutor(1) as net:
            row = run_session(scenario, 0, serve, net, False)
        self.assertFalse(row["actions"][0]["ok"])
        self.assertEqual(summary([row])["completed_flow_ms"]["n"], 0)


if __name__ == "__main__":
    unittest.main()
