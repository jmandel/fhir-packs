import unittest

from sync_workplan import synchronize


def plan(open_ids=(), active_ids=(), closed_ids=()):
    lines = []
    for section, marker, ids in (
        ("Open checks in priority order", " ", open_ids),
        ("In progress", " ", active_ids),
        ("Closed", "x", closed_ids),
    ):
        lines.append(f"## {section}")
        lines.extend(f"- [{marker}] **{key} · An observable behavior**" for key in ids)
    return "\n".join(lines)


class WorkplanTest(unittest.TestCase):
    def test_baseline_intake_close_reopen_and_noop(self):
        state = synchronize(plan(["TX-001"]), {}, "t1")
        self.assertEqual(state["history"][0]["kind"], "baseline")
        state = synchronize(plan(["TX-002"], ["TX-001"]), state, "t2")
        self.assertEqual(state["counts"]["remaining"], 2)
        state = synchronize(plan(["TX-002"], [], ["TX-001"]), state, "t3")
        self.assertEqual(state["counts"]["remaining"], 1)
        reopened = plan(["TX-002", "TX-001"])
        state = synchronize(reopened, state, "t4")
        self.assertEqual(state["history"][-1]["changes"], [
            {"id": "TX-001", "from": "closed", "to": "open"}
        ])
        self.assertEqual(synchronize(reopened, state, "t5"), state)
        edited = synchronize(reopened + "\nNotes changed.", state, "t6")
        self.assertEqual(edited["history"], state["history"])
        self.assertNotEqual(edited["source_sha256"], state["source_sha256"])

    def test_reject_deleted_duplicate_and_bad_checkbox(self):
        initial = plan(["TX-001", "TX-002"])
        previous = synchronize(initial, {}, "t1")
        for text in [plan(["TX-002"]), plan(["TX-001", "TX-001"]), initial.replace("[ ]", "[x]")]:
            with self.subTest(text=text), self.assertRaises(ValueError):
                synchronize(text, previous, "t2")

    def test_replay_counts_and_append_only_series(self):
        body = plan(["TX-001"]) + "\n## Integrated replay register\n"
        row = "| R1 | 2026-11-17 | " + "0" * 64 + " | 2 | 3 | 1 | 4 | 5 | — | — | flag | evidence |"
        state = synchronize(body + row, {}, "t1")
        self.assertEqual(state["replay_runs"][0]["comparable"], 6)
        self.assertEqual(state["replay_runs"][0]["selected"], 15)
        with self.assertRaises(ValueError):
            synchronize(body + row.replace("| 2 |", "| 1 |"), state, "t2")

    def test_release_series_keep_independent_denominators(self):
        header = plan(["TX-001"]) + "\n## R5 replay register\n"
        row = "| R5-1 | 2026-11-18 | " + "3" * 64 + " | 2 | 1 | 0 | 0 | 0 | — | — | none | evidence |"
        state = synchronize(header + row, {}, "t1")
        self.assertEqual(state["replay_runs"], [])
        self.assertEqual(state["r5_replay_runs"][0]["selected"], 3)
        with self.assertRaises(ValueError):
            synchronize(header + row.replace("| 2 |", "| 1 |"), state, "t2")

    def test_official_results_keep_runner_errors_and_skips_and_lost_passes(self):
        body = plan(["TX-001"]) + "\n## Official suite history\n"
        row = "| Q1 | 2026-11-17 | wide | 10 | 2 | 1 | 3 | 4 | 2 | evidence |"
        state = synchronize(body + row, {}, "t1")
        run = state["official_runs"][0]
        self.assertEqual((run["executed"], run["skipped"], run["lost_passes"]), (13, 3, 2))
        with self.assertRaises(ValueError):
            synchronize(body, state, "t2")

    def test_inconsistent_historical_counts_are_rejected(self):
        body = plan(["TX-001"])
        state = synchronize(body, {}, "t1")
        state["history"][0]["counts"]["remaining"] = 0
        with self.assertRaises(ValueError):
            synchronize(body, state, "t2")
