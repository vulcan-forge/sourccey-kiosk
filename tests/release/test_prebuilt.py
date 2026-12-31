import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/release"))
from await_main import await_main, compatible_parent
from unittest.mock import patch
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
        self.assertEqual(delays, [0.4, 0.4, 0.4])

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

    def test_prewarmed_pair_requires_parent_target_tag_and_attempt(self):
        warm = dict(self.run_info, head_sha="base", display_title="Prewarmed v1.0.0-rc.1 abc")
        pair = [dict(name=f"{crate}-arm64-v1.0.0-rc.1-abc-2", expired=False)
                for crate in ("kiosk", "robot")]

        def select(parent="base", assets=pair, **changes):
            return candidate([dict(warm, **changes)], "abc", "v1.0.0-rc.1",
                             lambda _: assets, parent)

        self.assertEqual(select(), (5, "-v1.0.0-rc.1-abc-2"))
        self.assertIsNone(select(parent=None))
        self.assertIsNone(select(parent="other"))
        self.assertIsNone(select(display_title="Prewarmed v1.0.0-rc.1 def"))
        self.assertIsNone(select(display_title="Native checks v1.0.0-rc.1"))
        self.assertIsNone(select(assets=self.pair))
        self.assertIsNone(select(run_attempt=3))
        self.assertIsNone(select(conclusion="failure"))
        self.assertIsNone(select(head_branch="other"))

    def test_prewarm_only_accepts_expected_main_transition(self):
        base, target = "1" * 40, "2" * 40
        tips = iter([base, base, target])
        waits = []
        await_main(base, target, "v1.0.0-rc.1", lambda: next(tips), waits.append)
        self.assertEqual(waits, [1, 1])
        with self.assertRaises(RuntimeError):
            await_main(base, target, "v1.0.0-rc.1", lambda: "other", self.fail)
        with self.assertRaises(TimeoutError):
            await_main(base, target, "v1.0.0-rc.1", lambda: base, lambda _: None)
        for sha, tag in [(base, "v1.0.0-rc.1"), ("main", "v1.0.0-rc.1"), (target, "v1.0.0")]:
            with self.assertRaises(ValueError):
                await_main(base, sha, tag, self.fail, self.fail)

    def test_prewarm_rejects_merged_or_changed_build_inputs(self):
        for parents, diff, expected in [("a b", "", None), ("a", "robot/src/lib.rs", None),
                                        ("a", ".github/workflows/manual-tests.yml", None),
                                        ("a", "", "a")]:
            with patch("await_main.git", side_effect=[parents, diff]):
                self.assertEqual(compatible_parent("b"), expected)
