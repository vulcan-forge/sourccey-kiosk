import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/release"))
from prebuilt import candidate, resolve


class CandidateTests(unittest.TestCase):
    def setUp(self):
        self.run_info = dict(
            id=5, head_sha="abc", head_branch="main", event="workflow_dispatch",
            conclusion="success", display_title="Native checks v1.0.0-rc.1",
            path=".github/workflows/manual-tests.yml", run_attempt=2,
        )
        self.pair = [
            dict(name=f"{crate}-arm64-v1.0.0-rc.1-2", expired=False)
            for crate in ("kiosk", "robot")
        ]

    def select(self, **changes):
        return candidate([dict(self.run_info, **changes)], "abc", "v1.0.0-rc.1",
                         lambda run: self.pair)

    def test_exact_pair(self):
        self.assertEqual(self.select(), (5, "-v1.0.0-rc.1-2"))

    def test_other_sources_are_ineligible(self):
        for field, other in dict(
            head_sha="def", head_branch="another", event="pull_request",
            conclusion="failure", display_title="Native checks v1.0.0-rc.2",
            path=".github/workflows/other.yml", run_attempt=3,
        ).items():
            with self.subTest(field=field):
                self.assertIsNone(self.select(**{field: other}))

    def test_no_partial_or_expired_reuse(self):
        self.pair[1]["expired"] = True
        self.assertIsNone(self.select())
        self.pair.pop()
        self.assertIsNone(self.select())

    def test_no_mixing_workflow_runs(self):
        self.assertIsNone(candidate(
            [self.run_info, dict(self.run_info, id=6)], "abc", "v1.0.0-rc.1",
            lambda run: [self.pair[run - 5]],
        ))

    def test_waits_for_a_complete_successful_pair(self):
        waiting = dict(self.run_info, conclusion=None)
        checks = iter([[], [waiting], [self.run_info], [self.run_info]])
        pairs = iter([self.pair[:1], self.pair])
        delays = []

        def request(path):
            if path.startswith("runs/"):
                self.assertEqual(path, "runs/5/artifacts")
                return {"artifacts": next(pairs)}
            return {"workflow_runs": next(checks)}

        self.assertEqual(
            resolve("abc", "v1.0.0-rc.1", True, request, delays.append),
            (5, "-v1.0.0-rc.1-2"),
        )
        self.assertEqual(delays, [1, 1, 1])

    def test_required_candidate_never_falls_back_to_an_old_success(self):
        for conclusion in ["failure", "cancelled", "timed_out"]:
            runs = [dict(self.run_info, conclusion=conclusion), self.run_info]
            with self.assertRaises(RuntimeError):
                resolve("abc", "v1.0.0-rc.1", True, lambda _: {"workflow_runs": runs})

    def test_only_unmarked_tags_allow_source_fallback(self):
        def empty(_):
            return {"workflow_runs": []}

        self.assertIsNone(resolve("abc", "v1.0.0-rc.1", False, empty, self.fail))
        with self.assertRaises(TimeoutError):
            resolve("abc", "v1.0.0-rc.1", True, empty, lambda _: None)
