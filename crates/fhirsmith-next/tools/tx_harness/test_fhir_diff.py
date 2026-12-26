"""Fast unit tests for `tools/tx_harness` pure core, path contract, and `replay_cmp.py` equivalence."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

TOOLS_DIR = Path(__file__).resolve().parents[1]
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from tx_harness import paths
from tx_harness.fhir_diff import (
    body_aspects,
    canon,
    classify_tx_op,
    diff_outcomes,
    diff_tx_traffic,
    expansion_rows,
    norm_str,
    parse_validator_outcomes,
    request_signature,
    response_aspects,
    strip_volatile,
)


class TestStripVolatileAndCanon(unittest.TestCase):
    def test_drops_volatile_fields_and_normalizes_strings(self) -> None:
        doc = {
            "resourceType": "ValueSet",
            "id": "ephemeral-123",
            "meta": {"versionId": "1"},
            "timestamp": "2026-01-01T00:00:00Z",
            "date": "2026-01-01",
            "lastUpdated": "2026-01-01T00:00:01Z",
            "identifier": [{"value": "urn:uuid:11111111-2222-3333-4444-555555555555"}],
            "text": {"status": "generated", "div": "<div>ignored</div>"},
            "url": "http://127.0.0.1:19401/r4/ValueSet/test",
            "note": "Checked cache a1b2c3d4-e5f6-4789-abcd-0123456789ef in 421 microseconds",
        }
        stripped = strip_volatile(doc)
        self.assertEqual(
            stripped,
            {
                "resourceType": "ValueSet",
                "url": "http://HOST/r4/ValueSet/test",
                "note": "Checked cache <uuid> in N microseconds",
            },
        )
        self.assertEqual(
            canon(doc),
            canon(
                {
                    "resourceType": "ValueSet",
                    "id": "different-id",
                    "url": "http://127.0.0.1:9999/r4/ValueSet/test",
                    "note": "Checked cache 99999999-8888-7777-6666-555555555555 in 7 microseconds",
                }
            ),
        )

    def test_norm_str_ig_dir(self) -> None:
        self.assertEqual(
            norm_str("/tmp/ig-run/input/fsh/foo.fsh at 127.0.0.1:8080", ig_dir="/tmp/ig-run"),
            "<IG>/input/fsh/foo.fsh at HOST",
        )


class TestExpansionRows(unittest.TestCase):
    def test_flattens_nested_contains_with_depths(self) -> None:
        exp = {
            "total": 3,
            "contains": [
                {
                    "system": "http://example.org/cs",
                    "code": "ROOT",
                    "display": "Root",
                    "contains": [
                        {
                            "system": "http://example.org/cs",
                            "code": "CHILD",
                            "display": "Child",
                            "contains": [
                                {"system": "http://example.org/cs", "code": "LEAF"}
                            ],
                        }
                    ],
                }
            ],
        }
        rows = expansion_rows(exp)
        self.assertEqual(
            rows,
            [
                (0, {"system": "http://example.org/cs", "code": "ROOT", "display": "Root"}),
                (1, {"system": "http://example.org/cs", "code": "CHILD", "display": "Child"}),
                (2, {"system": "http://example.org/cs", "code": "LEAF"}),
            ],
        )


class TestResponseAspects(unittest.TestCase):
    def test_semantic_text_survives_narrative_masking(self) -> None:
        def match(text, div):
            return {
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "match", "valueCodeableConcept": {"text": text}},
                    {
                        "name": "source",
                        "resource": {
                            "resourceType": "ValueSet",
                            "text": {"status": "generated", "div": div},
                        },
                    },
                ],
            }

        a = match("alpha", "<div>A</div>")
        self.assertEqual(body_aspects(a, match("alpha", "<div>B</div>")), [])
        self.assertEqual(
            body_aspects(a, match("beta", "<div>A</div>")), ["param:match"]
        )
        req = {"method": "POST", "path": "/ValueSet/$validate-code"}
        self.assertNotEqual(
            request_signature(dict(req, req_body=a)),
            request_signature(dict(req, req_body=match("beta", "<div>A</div>"))),
        )

    def test_repeated_codes_compare_every_occurrence(self) -> None:
        def vs(**first):
            return {
                "resourceType": "ValueSet",
                "expansion": {
                    "contains": [
                        {"system": "s", "code": "x", **first},
                        {"code": "parent", "contains": [{"system": "s", "code": "x"}]},
                    ]
                },
            }

        for fields, aspect in [
            ({"display": "changed"}, "display"),
            ({"inactive": True}, "flags"),
            ({"designation": [{"value": "changed"}]}, "designations"),
            ({"property": [{"code": "p", "valueString": "changed"}]}, "properties"),
            ({"_display": {"extension": [{"url": "urn:example"}]}}, "contains-fields"),
        ]:
            with self.subTest(aspect=aspect):
                self.assertEqual(body_aspects(vs(**fields), vs()), [aspect])
        self.assertEqual(body_aspects(vs(), vs()), [])

    def test_expansion_declarations_and_unclassified_fields(self) -> None:
        def vs(**fields):
            return {"resourceType": "ValueSet", "expansion": fields}

        declared = vs(property=[{"code": "p", "uri": "urn:one"}])
        changed = vs(property=[{"code": "p", "uri": "urn:two"}])
        self.assertEqual(body_aspects(declared, changed), ["expansion-property"])
        self.assertEqual(body_aspects(vs(), declared), ["expansion-property"])
        self.assertEqual(body_aspects(vs(next="page2"), vs()), ["expansion-fields"])
        self.assertEqual(body_aspects(vs(timestamp="a"), vs(timestamp="b")), [])
        missing = {"resourceType": "ValueSet"}
        self.assertEqual(body_aspects(vs(), missing), ["expansion"])
        self.assertEqual(body_aspects(missing, vs()), ["expansion"])

    def test_valueset_expansion_aspects(self) -> None:
        base = {
            "status": 200,
            "resp_body": {
                "resourceType": "ValueSet",
                "url": "http://example.org/vs",
                "expansion": {
                    "total": 2,
                    "offset": 0,
                    "parameter": [
                        {"name": "version", "valueUri": "http://example.org/cs|1.0"},
                        {"name": "used-codesystem", "valueUri": "http://example.org/cs|1.0"},
                    ],
                    "contains": [
                        {"system": "http://example.org/cs", "code": "A", "display": "Alpha"},
                        {"system": "http://example.org/cs", "code": "B", "display": "Beta"},
                    ],
                },
            },
        }
        reordered = {
            "status": 200,
            "resp_body": {
                "resourceType": "ValueSet",
                "url": "http://example.org/vs",
                "expansion": {
                    "total": 2,
                    "offset": 0,
                    "parameter": [
                        {"name": "used-codesystem", "valueUri": "http://example.org/cs|1.0"},
                        {"name": "version", "valueUri": "http://example.org/cs|1.0"},
                    ],
                    "contains": [
                        {"system": "http://example.org/cs", "code": "B", "display": "Beta"},
                        {"system": "http://example.org/cs", "code": "A", "display": "Alpha-2"},
                    ],
                },
            },
        }
        self.assertEqual(response_aspects(base, reordered), ["order", "display"])
        self.assertEqual(
            response_aspects(base, reordered, check_param_order=True),
            ["order", "display", "param-order"],
        )

    def test_parameters_ignores_diagnostics_and_checks_order_optionally(self) -> None:
        a = {
            "status": 200,
            "body": {
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "result", "valueBoolean": True},
                    {"name": "display", "valueString": "Male"},
                    {"name": "diagnostics", "valueString": "rust timing"},
                ],
            },
        }
        b = {
            "status": 200,
            "body": {
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "display", "valueString": "Male"},
                    {"name": "result", "valueBoolean": True},
                    {"name": "diagnostics", "valueString": "js timing"},
                ],
            },
        }
        self.assertEqual(response_aspects(a, b, body_key="body"), [])
        self.assertEqual(
            response_aspects(a, b, body_key="body", check_param_order=True),
            ["param-order"],
        )

    def test_bundle_recursion_option(self) -> None:
        a = {
            "status": 200,
            "resp_body": {
                "resourceType": "Bundle",
                "type": "batch-response",
                "entry": [
                    {
                        "response": {"status": "200 OK"},
                        "resource": {
                            "resourceType": "Parameters",
                            "parameter": [{"name": "result", "valueBoolean": True}],
                        },
                    }
                ],
            },
        }
        b = {
            "status": 200,
            "resp_body": {
                "resourceType": "Bundle",
                "type": "batch-response",
                "entry": [
                    {
                        "response": {"status": "200 OK"},
                        "resource": {
                            "resourceType": "Parameters",
                            "parameter": [{"name": "result", "valueBoolean": False}],
                        },
                    }
                ],
            },
        }
        self.assertEqual(response_aspects(a, b, recurse_bundles=False), ["body"])
        self.assertEqual(response_aspects(a, b, recurse_bundles=True), ["entry:param:result"])


class TestOutcomesDiff(unittest.TestCase):
    def test_parse_and_diff_outcomes(self) -> None:
        oo_rust = {
            "resourceType": "Bundle",
            "entry": [
                {
                    "resource": {
                        "resourceType": "OperationOutcome",
                        "extension": [
                            {
                                "url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-file",
                                "valueString": "/tmp/a/Patient-1.json",
                            }
                        ],
                        "issue": [
                            {
                                "severity": "warning",
                                "code": "code-invalid",
                                "extension": [
                                    {
                                        "url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
                                        "valueCode": "MSG_1",
                                    }
                                ],
                                "details": {
                                    "text": "Checked 127.0.0.1:19401 in 12 microseconds"
                                },
                                "expression": ["Patient.gender"],
                            }
                        ],
                    }
                },
                {
                    "resource": {
                        "resourceType": "OperationOutcome",
                        "extension": [
                            {
                                "url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-file",
                                "valueString": "/tmp/a/Obs-2.json",
                            }
                        ],
                        "issue": [
                            {
                                "severity": "error",
                                "code": "invalid",
                                "details": {"text": "Rust only error"},
                                "expression": ["Observation.code"],
                            }
                        ],
                    }
                },
            ],
        }
        oo_js = {
            "resourceType": "Bundle",
            "entry": [
                {
                    "resource": {
                        "resourceType": "OperationOutcome",
                        "extension": [
                            {
                                "url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-file",
                                "valueString": "/tmp/b/Patient-1.json",
                            }
                        ],
                        "issue": [
                            {
                                "severity": "warning",
                                "code": "code-invalid",
                                "details": {
                                    "text": "Checked 127.0.0.1:19402 in 99 microseconds"
                                },
                                "expression": ["Patient.gender"],
                            }
                        ],
                    }
                },
                {
                    "resource": {
                        "resourceType": "OperationOutcome",
                        "extension": [
                            {
                                "url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-file",
                                "valueString": "/tmp/b/Obs-2.json",
                            }
                        ],
                        "issue": [],
                    }
                },
            ],
        }
        parsed_r = parse_validator_outcomes(oo_rust)
        parsed_j = parse_validator_outcomes(oo_js)
        diff = diff_outcomes(parsed_r, parsed_j)
        self.assertEqual(diff["total_resources"], 2)
        self.assertEqual(diff["equal_resources"], 1)
        self.assertEqual(diff["differing_resource_count"], 1)
        self.assertEqual(diff["total_issue_diffs"], 1)
        self.assertEqual(diff["differing_resources"][0]["file"], "Obs-2.json")

        # abspath key_mode preserves absolute path for schema_validate_outputs.py
        parsed_abs = parse_validator_outcomes(oo_rust, key_mode="abspath")
        self.assertIn("/tmp/a/Patient-1.json", parsed_abs)


class TestDiffTxTraffic(unittest.TestCase):
    def test_pairs_requests_ignoring_cache_id_and_diffs_responses(self) -> None:
        rust_recs = [
            {
                "seq": 1,
                "method": "GET",
                "path": "/r4/metadata?mode=terminology",
                "req_body": None,
                "status": 200,
                "resp_body": {
                    "resourceType": "TerminologyCapabilities",
                    "software": {"name": "fhirsmith-next"},
                },
            },
            {
                "seq": 2,
                "method": "POST",
                "path": "/r4/ValueSet/$validate-code",
                "req_body": {
                    "resourceType": "Parameters",
                    "parameter": [
                        {"name": "cache-id", "valueId": "11111111-1111-1111-1111-111111111111"},
                        {"name": "code", "valueCode": "male"},
                    ],
                },
                "status": 200,
                "resp_body": {
                    "resourceType": "Parameters",
                    "parameter": [{"name": "result", "valueBoolean": True}],
                },
            },
            {
                "seq": 3,
                "method": "POST",
                "path": "/r4/CodeSystem/$lookup",
                "req_body": {
                    "resourceType": "Parameters",
                    "parameter": [{"name": "code", "valueCode": "X"}],
                },
                "status": 200,
                "resp_body": {
                    "resourceType": "Parameters",
                    "parameter": [{"name": "display", "valueString": "RustDisplay"}],
                },
            },
        ]
        js_recs = [
            {
                "seq": 1,
                "method": "GET",
                "path": "/r4/metadata?mode=terminology",
                "req_body": None,
                "status": 200,
                "resp_body": {
                    "resourceType": "TerminologyCapabilities",
                    "software": {"name": "FHIRsmith"},
                },
            },
            {
                "seq": 2,
                "method": "POST",
                "path": "/r4/ValueSet/$validate-code",
                "req_body": {
                    "resourceType": "Parameters",
                    "parameter": [
                        {"name": "cache-id", "valueId": "22222222-2222-2222-2222-222222222222"},
                        {"name": "code", "valueCode": "male"},
                    ],
                },
                "status": 200,
                "resp_body": {
                    "resourceType": "Parameters",
                    "parameter": [{"name": "result", "valueBoolean": True}],
                },
            },
            {
                "seq": 3,
                "method": "POST",
                "path": "/r4/CodeSystem/$lookup",
                "req_body": {
                    "resourceType": "Parameters",
                    "parameter": [{"name": "code", "valueCode": "X"}],
                },
                "status": 200,
                "resp_body": {
                    "resourceType": "Parameters",
                    "parameter": [{"name": "display", "valueString": "JsDisplay"}],
                },
            },
        ]
        self.assertEqual(request_signature(rust_recs[1]), request_signature(js_recs[1]))
        self.assertEqual(classify_tx_op(rust_recs[0]), "metadata?mode=terminology")
        self.assertEqual(classify_tx_op(rust_recs[1]), "ValueSet/$validate-code")

        diff = diff_tx_traffic(rust_recs, js_recs)
        self.assertEqual(diff["paired_equal"], 1)
        self.assertEqual(diff["paired_metadata_only"], 1)
        self.assertEqual(diff["paired_functional_diff_count"], 1)
        self.assertEqual(diff["rust_only_req_count"], 0)
        self.assertEqual(diff["js_only_req_count"], 0)
        self.assertEqual(diff["functional_diffs"][0]["aspects"], ["param:display"])


class TestPathsContract(unittest.TestCase):
    def test_env_overrides_and_nvm_fallback(self) -> None:
        env = {
            "FHIRSMITH_SCRATCH": "/tmp/custom-scratch/fn",
            "FHIRSMITH_EDITIONS": "/tmp/custom-editions",
            "FHIRSMITH_CLASSIC_DIR": "/tmp/custom-classic",
            "FHIRSMITH_VALIDATOR_JAR": "/tmp/custom-validator.jar",
            "FHIRSMITH_NODE_BIN": "/tmp/custom-node",
            "FHIRSMITH_JS_REPO": "/tmp/custom-js",
        }
        with mock.patch.dict(os.environ, env, clear=False):
            self.assertEqual(paths.fhirsmith_scratch(), Path("/tmp/custom-scratch/fn"))
            self.assertEqual(paths.editions_dir(), Path("/tmp/custom-editions"))
            self.assertEqual(paths.classic_dir(), Path("/tmp/custom-classic"))
            self.assertEqual(paths.validator_jar(), Path("/tmp/custom-validator.jar"))
            self.assertEqual(paths.node_bin(), Path("/tmp/custom-node"))
            self.assertEqual(paths.js_repo(), Path("/tmp/custom-js"))

        with tempfile.TemporaryDirectory() as td:
            home = Path(td)
            for ver in ("v18.15.0", "v24.16.0", "v20.11.1"):
                p = home / ".nvm/versions/node" / ver / "bin/node"
                p.parent.mkdir(parents=True)
                p.write_text("#!/bin/sh\n")
            self.assertEqual(
                paths._find_nvm_node(home),
                home / ".nvm/versions/node/v24.16.0/bin/node",
            )


class TestReplayCmpEquivalence(unittest.TestCase):
    def test_replay_cmp_against_task257_capture(self) -> None:
        scratch = paths.fhirsmith_scratch()
        rs_dir = scratch / "task147/replay/gate-t261b-r4/p1"
        js_dir = scratch / "task257/replay/jsnew-r4/p1"
        if not (rs_dir / "candidate/results.ndjson").is_file() or not (
            js_dir / "candidate/results.ndjson"
        ).is_file():
            self.skipTest("task147/task257 replay captures not present on this machine")

        script = paths.repo_root() / "tools/gate/replay_cmp.py"
        res = subprocess.run(
            [sys.executable, str(script), str(rs_dir), str(js_dir)],
            capture_output=True,
            text=True,
            check=True,
        )
        expected = (
            "calls 3534; equal 3491; differing 43\n"
            "   3491 same\n"
            "     23 CapabilityStatement\n"
            "     17 TerminologyCapabilities\n"
            "      3 body\n"
            "differing by operation: {'metadata': 40, 'ValueSet/$expand': 3}\n"
        )
        self.assertEqual(res.stdout, expected)

    def test_parameters_issues_order_tolerated(self):
        a = {
            "resourceType": "Parameters",
            "parameter": [
                {"name": "result", "valueBoolean": False},
                {
                    "name": "issues",
                    "resource": {
                        "resourceType": "OperationOutcome",
                        "issue": [
                            {"severity": "information", "code": "code-invalid", "details": {"text": "A"}},
                            {"severity": "information", "code": "business-rule", "details": {"text": "B"}},
                        ],
                    },
                },
            ],
        }
        b = {
            "resourceType": "Parameters",
            "parameter": [
                {"name": "result", "valueBoolean": False},
                {
                    "name": "issues",
                    "resource": {
                        "resourceType": "OperationOutcome",
                        "issue": [
                            {"severity": "information", "code": "business-rule", "details": {"text": "B"}},
                            {"severity": "information", "code": "code-invalid", "details": {"text": "A"}},
                        ],
                    },
                },
            ],
        }
        c = {
            "resourceType": "Parameters",
            "parameter": [
                {"name": "result", "valueBoolean": False},
                {
                    "name": "issues",
                    "resource": {
                        "resourceType": "OperationOutcome",
                        "issue": [
                            {"severity": "information", "code": "business-rule", "details": {"text": "CHANGED"}},
                            {"severity": "information", "code": "code-invalid", "details": {"text": "A"}},
                        ],
                    },
                },
            ],
        }
        self.assertEqual(body_aspects(a, b), [])
        self.assertEqual(body_aspects(a, c), ["param:issues"])


if __name__ == "__main__":
    unittest.main()
