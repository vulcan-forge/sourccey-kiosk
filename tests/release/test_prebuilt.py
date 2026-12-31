import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/release"))
from prebuilt import candidate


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
