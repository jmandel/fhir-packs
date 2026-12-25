"""Run with python3 -m unittest discover -s tools."""

import copy
import unittest

from replay_r4_report import comparison_verdict

SOURCE = "https://reference.example/r4/ValueSet"
TARGET = "http://localhost:8080/service/ValueSet"
SEARCH = "ValueSet?search"


def bundle(links):
    return {
        "resourceType": "Bundle",
        "type": "searchset",
        "total": 2,
        "link": [{"relation": r, "url": url} for r, url in links],
    }


def compare(a, b, operation=SEARCH, flags=(), same_status=True):
    return comparison_verdict(a, b, operation, SOURCE, same_status, flags, TARGET)


class PublisherReviewTest(unittest.TestCase):
    def test_review_requires_original_inputs_and_both_observed_answers(self):
        from architecture_fixtures import publisher_answer_digest, publisher_review

        call = {"op": "ValueSet/$validate-code", "path": "/r4/ValueSet/$validate-code",
                "status": 200, "method": "POST"}
        body = {"resourceType": "Parameters", "parameter": [{"name": "result", "valueBoolean": True}]}
        reference = publisher_answer_digest("http://localhost:8000", call, body)
        changed = {"resourceType": "Parameters", "parameter": [{"name": "result", "valueBoolean": False}]}
        candidate = publisher_answer_digest("http://localhost:8000", call, changed)
        record = {"source_sha256": "source", "answer_sha256": [reference, candidate], "judgment": "edition-selection"}
        self.assertEqual(publisher_review(record, "source", reference, candidate), "edition-selection")
        self.assertEqual(publisher_review(record, "other", reference, candidate), "unverified-input")
        self.assertEqual(publisher_review(record, "source", candidate, reference), "needs-review")
        error_status = publisher_answer_digest("http://localhost:8000", {**call, "status": 422}, changed)
        self.assertEqual(publisher_review(record, "source", reference, error_status), "needs-review")
        self.assertEqual(publisher_review(None, "source", reference, candidate), "needs-review")


class ReplayComparisonTest(unittest.TestCase):
    def test_redundant_issue_location(self):
        op = "ValueSet/$batch-validate-code"
        issue = {"severity": "error", "code": "invalid", "expression": ["Coding.code"]}
        def wrap(i):
            outcome = {"resourceType": "OperationOutcome", "issue": [i]}
            return {"resourceType": "Parameters", "parameter": [{"name": "validation", "resource": outcome}]}
        legacy = {**issue, "location": ["Coding.code"]}
        self.assertEqual(compare(wrap(issue), wrap(legacy), op), ("match", ["redundant-issue-location"]))
        for different in [{**legacy, "location": ["Coding.system"]},
                          {**legacy, "_location": [{"id": "path-metadata"}]},
                          {**legacy, "severity": "warning"},
                          {k: v for k, v in legacy.items() if k != "expression"}]:
            self.assertEqual(compare(wrap(issue), wrap(different), op)[0], "mismatch")

    def test_execution_trace_is_opt_in_and_preserves_diagnostics(self):
        op = "CodeSystem/$validate-code"
        response = {"resourceType": "Parameters", "parameter": [{"name": "result", "valueBoolean": False}]}
        def with_trace(text):
            return {**response, "parameter": [*response["parameter"], {"name":"diagnostics","valueString":text}]}
        trace = with_trace('0 0 : start\r\n16 16: tx-op\r\n16 0: 0ms checking CodeSystem')
        flag = "validation-execution-trace"
        self.assertEqual(compare(trace, response, op)[0], "mismatch")
        self.assertEqual(compare(trace, response, op, [flag]), ("tolerated", [flag]))
        self.assertEqual(compare(with_trace("Unknown code X"), response, op, [flag])[0], "mismatch")
        changed = copy.deepcopy(trace)
        changed["parameter"][0]["valueBoolean"] = True
        self.assertEqual(compare(changed, response, op, [flag])[0], "mismatch")

    def test_timing_prefix_cannot_hide_other_diagnostics_or_extensions(self):
        op = "CodeSystem/$validate-code"
        def wrap(*items):
            return {"resourceType": "Parameters", "parameter": list(items)}
        pure = {"name": "diagnostics", "valueString": "0ms tx-op\n2ms validation"}
        self.assertEqual(compare(wrap(pure), wrap(), op)[0], "match")
        with_error = {**pure, "valueString": pure["valueString"] + "\nUnknown release"}
        with_extension = {**pure, "extension": [{"url": "urn:example:issue", "valueCode": "error"}]}
        for item in (with_error, with_extension):
            self.assertEqual(compare(wrap(item), wrap(), op)[0], "mismatch")

    def test_empty_search_entries(self):
        a = {**bundle([("self", SOURCE)]), "total": 0}
        b = {**bundle([("self", TARGET)]), "total": 0}
        self.assertEqual(compare(a, {**b, "entry": []}), ("match", ["empty-search-entries"]))
        for fields in ({"total": 1}, {"entry": [{}]}, {"entry": None}):
            self.assertEqual(compare(a, {**b, **fields})[0], "mismatch")

    def test_opaque_page_and_semantic_self(self):
        a = bundle(
            [("self", SOURCE + "?name=a%20b&status=active"), ("next", "?page=2")]
        )
        b = bundle(
            [("next", "/continue/session/42"), ("self", "?status=active&name=a+b")]
        )
        self.assertEqual(compare(a, b), ("match", ["search-navigation"]))
        b["link"][1]["url"] = "?name=a+b&status=draft"
        self.assertEqual(compare(a, b)[0], "mismatch")

    def test_differences_in_navigation_and_results(self):
        a = bundle([("next", "?page=2")])
        for relation, bad in [
            ("previous", "?page=2"),
            ("next", ""),
            ("next", "javascript:void(0)"),
            ("next", "#fragment"),
            ("next", "https://127.0.0.1:bad/route"),
        ]:
            with self.subTest(bad=bad):
                self.assertEqual(compare(a, bundle([(relation, bad)]))[0], "mismatch")
        b = copy.deepcopy(a)
        b["total"] = 3
        self.assertEqual(compare(a, b)[0], "mismatch")
        self.assertEqual(compare(a, a, same_status=False)[0], "mismatch")

    def test_entry_addresses_and_canonical_ids(self):
        a = bundle([("self", SOURCE)])
        a["entry"] = [
            {
                "fullUrl": SOURCE + "/abc",
                "resource": {
                    "resourceType": "ValueSet",
                    "id": "abc",
                    "url": "http://example.org/vs",
                },
            }
        ]
        b = copy.deepcopy(a)
        b["link"][0]["url"] = TARGET
        b["entry"][0]["fullUrl"] = TARGET + "/abc"
        self.assertEqual(compare(a, b)[0], "match")
        for key, value in [
            ("fullUrl", TARGET + "/def"),
            ("fullUrl", "https://external.org/ValueSet/abc"),
            ("resource", {**a["entry"][0]["resource"], "url": TARGET + "/abc"}),
        ]:
            changed = copy.deepcopy(b)
            changed["entry"][0][key] = value
            self.assertEqual(compare(a, changed)[0], "mismatch")
        del b["entry"][0]["fullUrl"]
        self.assertEqual(compare(a, b)[0], "mismatch")

    def test_expansion_timestamp_must_still_be_present_and_valid(self):
        a = {
            "resourceType": "ValueSet",
            "expansion": {"timestamp": "2026-01-01T00:00:00Z"},
        }
        for stamp, expected in (
            ("2025-08-13T09:14:02+01:00", "match"),
            ("broken", "mismatch"),
            (None, "mismatch"),
        ):
            b = {
                "resourceType": "ValueSet",
                "expansion": {"timestamp": stamp} if stamp else {},
            }
            self.assertEqual(compare(a, b, "ValueSet/$expand")[0], expected)

    def test_optional_boundary_links_require_flag(self):
        a = bundle([("self", SOURCE), ("first", "?page=1")])
        b = bundle([("self", TARGET)])
        self.assertEqual(compare(a, b)[0], "mismatch")
        self.assertEqual(
            compare(a, b, flags=["optional-boundary-links"]),
            ("tolerated", ["optional-boundary-links"]),
        )

    def test_named_parameters_preserve_batch_order_and_types(self):
        def params(items):
            return {"resourceType": "Parameters", "parameter": items}

        result = {"name": "result", "valueBoolean": True}
        code = {"name": "code", "valueCode": "1"}
        a = params([result, code])
        b = params([code, result])
        op = "CodeSystem/$validate-code"
        self.assertEqual(compare(a, b, op), ("match", ["parameter-name-order"]))
        wrong = params([code, {**result, "valueBoolean": 1}])
        self.assertEqual(compare(a, wrong, op)[0], "mismatch")
        entries = [{"name": "validation", "resource": v} for v in (a, wrong)]
        self.assertEqual(
            compare(
                params(entries), params(entries[::-1]), "ValueSet/$batch-validate-code"
            )[0],
            "mismatch",
        )

    def test_only_original_unversioned_coding_can_gain_resolved_version(self):
        coding = {"system": "http://example.org/cs", "code": "a"}
        echoed = {
            "name": "codeableConcept",
            "valueCodeableConcept": {"coding": [coding]},
        }
        original = {"req_body": {"parameter": [echoed]}}
        a = {
            "resourceType": "Parameters",
            "parameter": [
                {"name": "result", "valueBoolean": True},
                {"name": "version", "valueString": "1"},
                {"name": "system", "valueUri": coding["system"]},
                {"name": "code", "valueCode": "a"},
                echoed,
            ],
        }
        b = copy.deepcopy(a)
        nested = b["parameter"][-1]["valueCodeableConcept"]["coding"][0]
        rule = "resolved-coding-version-echo"
        for version, expected in (("1", "tolerated"), ("2", "mismatch")):
            nested["version"] = version
            self.assertEqual(
                comparison_verdict(
                    a,
                    b,
                    "ValueSet/$validate-code",
                    SOURCE,
                    True,
                    [rule],
                    original=original,
                )[0],
                expected,
            )
        self.assertEqual(compare(a, b, "ValueSet/$validate-code")[0], "mismatch")

    def test_expansion_order_tolerance_preserves_full_rows_and_tree(self):
        def vs(rows):
            return {"resourceType": "ValueSet", "expansion": {"contains": rows}}

        one, two = {"code": "1"}, {"code": "2", "display": "Two"}
        a, b = vs([one, two]), vs([two, one])
        op, flags = "ValueSet/$expand", ["expansion-sibling-order"]
        self.assertEqual(compare(a, b, op)[0], "mismatch")
        self.assertEqual(compare(a, b, op, flags), ("tolerated", flags))
        for rows in (
            [one, one, two],
            [{**one, "contains": [two]}],
            [one, {"code": "2"}],
        ):
            self.assertEqual(compare(a, vs(rows), op, flags)[0], "mismatch")
