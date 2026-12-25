import unittest
from unittest.mock import patch

from compare_workflows import compare, match_runs, request_timings


class WorkflowComparison(unittest.TestCase):
    def test_request_latency_includes_disputed_answers_and_excludes_different_inputs(self):
        def row(code, ok, latency):
            return {
                "actions": [],
                "ms": latency + 2,
                "ok": ok,
                "events": [
                    {
                        "op": "validate",
                        "step": 1,
                        "coding": ["urn:system", code],
                        "http_ms": latency,
                        "status": 200,
                    }
                ],
            }

        left, right = row("A", True, 1), row("A", False, 5)
        result = request_timings([(left, right), (left, row("B", True, 20))])
        self.assertEqual(result["matched"]["validate_http_ms"]["right"], {"n": 1, "p50": 5, "p95": 5})
        self.assertEqual(result["matched"]["all_steps_issued_session_ms"]["right"]["p95"], 7)
        self.assertEqual(result["unpaired_requests"]["right"]["validate"], 1)

    def test_visible_target_can_be_compared_after_failed_validation(self):
        def session(ok, latency):
            return {
                "id": "picker",
                "ok": ok,
                "ms": 30,
                "events": [
                    {
                        "step": 0,
                        "edit_index": 0,
                        "final_edit": True,
                        "target_requested": True,
                        "edit_to_answer_ms": latency,
                        "finish_ms": latency,
                        "rows": 3,
                        "stale": False,
                        "rank": 2,
                        "problems": [],
                    }
                ],
            }

        left, right = session(False, 15), session(True, 20)
        result = compare([(left, right)])
        self.assertEqual(result["left"]["paired_target_final_edit_to_page_ms"]["p95"], 15)
        self.assertEqual(result["right"]["paired_success_session_ms"]["n"], 0)
        left["events"][0]["problems"] = ["out-of-binding coding"]
        self.assertEqual(compare([(left, right)])["right"]["paired_target_final_edit_to_page_ms"]["n"], 0)

    def test_different_source_verification_cannot_be_paired(self):
        settings = {"inputs": {}, "seed": 3, "clients": 1, "copies": 1}
        verified = dict(settings, identity_sources={"urn:example": {"version": "1", "sha256": "abc"}})
        with patch("compare_workflows.load_run", side_effect=[(settings, {}), (verified, {})]):
            with self.assertRaisesRegex(ValueError, "identity verification"):
                match_runs("unchecked", "checked")


if __name__ == "__main__":
    unittest.main()
