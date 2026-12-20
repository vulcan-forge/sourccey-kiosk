"""Synthetic host and gauge data only. Never access hardware."""

import io
import json
import sys
import tempfile
import unittest
import zipfile
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy"))
import battery_learning as bl


def reading(**changes):
    return dict(
        dict(
            ma=0,
            mv=13000,
            flags=0,
            temp_c=25,
            fc=False,
            status=4,
            qen=True,
            rest=False,
            vok=False,
            rup_dis=False,
            qmax=10000,
            fcc=9950,
            remaining=100,
        ),
        **changes,
    )


def snapshot(**changes):
    blocks = {
        "64": ("00" * 7) + "04",
        "81": "003c004b0028",
        "80.1": "00" * 21 + "0bb8",
        "88": "ff550011",
        "89": "ffff0012",
        "104": "1234567812345678",
    }
    return dict(sample=reading(**changes), blocks=blocks)


class LearningTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.enterContext(redirect_stdout(io.StringIO()))
        self.now = 0
        clock = self.enterContext(patch.object(bl, "time"))
        clock.monotonic.side_effect = lambda: self.now
        clock.time.side_effect = lambda: self.now
        clock.sleep.side_effect = self.sleep

    def sleep(self, secs):
        self.now += secs

    def host(self):
        t = self.now // 5 * 5
        current = -1.9 if 5 <= t < 80 else 0.25
        return dict(
            mode="observe",
            sample=dict(
                control={"actions_enabled": False},
                battery=dict(
                    healthy=True,
                    chem_id=0x4203,
                    sampled_at=t,
                    max_error=1,
                    current_a=current,
                    voltage=13.6,
                ),
            ),
        )

    def test_survey_waits_for_real_changes_and_ignores_duplicates(self):
        bl.survey(self.host, self.root)
        run = bl.latest(self.root)
        events = [
            json.loads(line)
            for line in (run / "measurements.jsonl").read_text().splitlines()
        ]
        samples = [e["sample"]["sampled_at"] for e in events if "sample" in e]
        self.assertEqual(samples, sorted(set(samples)))
        self.assertTrue(events[-1]["candidate"])
        self.assertEqual(events[-1]["mean_draw_ma"], 1900)
        self.assertEqual(events[-1]["after_ma"], 250)
        bl.progress(self.root)
        with self.assertRaises(ValueError):
            bl.export(self.root)

    def test_current_filter_ramp_is_not_the_steady_load(self):
        ramp = [-158, -759, -1197, -1500, -1728, -1878, -1992, -2067]
        steady = [-2127, -2167, -2200, -2222, -2234, -2238, -2253]
        summary = bl.check_load(ramp + steady)
        self.assertTrue(summary["candidate"])
        self.assertEqual(summary["mean_draw_ma"], round(sum(steady) / -7))
        self.assertFalse(bl.check_load(steady + [-3000])["candidate"])

    def test_stale_missing_movement_and_faults_block_survey(self):
        for change in (
            {"voltage": 12.4},
            {"current_a": float("nan")},
            {"sampled_at": -16},
            {"max_error": 100},
            {"healthy": False},
            {"chem_id": 263},
        ):
            state = self.host()
            state["sample"]["battery"].update(change)
            with self.assertRaises(ValueError):
                bl.survey(lambda: state, self.root)
        state = self.host()
        state["sample"]["control"]["actions_enabled"] = True
        with self.assertRaises(ValueError):
            bl.survey(lambda: state, self.root)
        self.assertFalse((self.root / "latest.json").exists())

    def test_steady_positive_current_times_out(self):
        def plugged():
            state = self.host()
            state["sample"]["battery"]["current_a"] = 0.3
            return state

        with self.assertRaisesRegex(ValueError, "No clear change"):
            bl.survey(plugged, self.root)
        self.assertLess(self.now, 80)

    def test_variable_or_small_load_is_not_qualified(self):
        for draws in ([-250] * 10, [-1900, -3200] * 5, [-1600, -2200] * 5, [-2000] * 3):
            self.assertFalse(bl.check_load(draws)["candidate"])

    def test_reference_check_does_not_change_gauge_and_invalidates_old_result(self):
        gauge = Mock()
        gauge.snapshot.return_value = snapshot()
        gauge.read.return_value = reading(ma=-1980)
        bl.calibrate(gauge, self.root, -2000, 13000)
        report = self.root / "reference.json"
        self.assertTrue(json.loads(report.read_text())["within_tolerance"])
        for current in (-2450, 2000):
            gauge.read.return_value = reading(ma=current)
            with self.assertRaises(ValueError):
                bl.calibrate(gauge, self.root, -2000, 13000)
            self.assertFalse(json.loads(report.read_text())["within_tolerance"])
        self.assertEqual({c[0] for c in gauge.mock_calls}, {"read", "snapshot"})

    def test_prior_06_is_never_proof_or_reset(self):
        gauge = Mock()
        gauge.snapshot.return_value = snapshot(status=6, qmax=13379)
        with self.assertRaisesRegex(ValueError, "previously learned"):
            bl.monitor(gauge, self.root)
        self.assertEqual([c[0] for c in gauge.mock_calls], ["snapshot"])
        self.assertEqual(len(list(self.root.glob("backup-*"))), 1)

    def test_04_needs_reference_and_valid_profile(self):
        gauge = Mock()
        gauge.snapshot.return_value = snapshot()
        with self.assertRaisesRegex(ValueError, "reference"):
            bl.monitor(gauge, self.root)
        broken = snapshot()
        broken["blocks"]["64"] = "00" * 8
        with self.assertRaises(ValueError):
            bl.Cycle(broken)

    def test_stale_or_invalid_cycles_cannot_advance(self):
        for invalid in (
            dict(qen=False),
            dict(flags=0x8000),
            dict(status=6),
            dict(temp_c=52),
            dict(ma=-2000),
        ):
            cycle = bl.Cycle(snapshot())
            with self.assertRaises(ValueError):
                cycle.step(reading(**invalid), 0)
        cycle = bl.Cycle(snapshot())
        cycle.step(reading(ma=1000, vok=True), 0)
        with self.assertRaises(ValueError):
            cycle.step(reading(fc=True), 35)

    def test_relaxation_requires_gauge_flags_and_no_load(self):
        cycle = bl.Cycle(snapshot())
        cycle.step(reading(ma=1000, vok=True), 0)
        cycle.step(reading(ma=200, fc=True), 5)
        for t in range(10, 7250, 10):
            self.assertEqual(
                cycle.step(reading(status=5, rest=True, vok=True), t), bl.FULL
            )
        with self.assertRaises(ValueError):
            cycle.step(reading(ma=-400, status=5), 7250)

    def test_termination_under_load_and_suspect_06_are_faults(self):
        cycle = bl.Cycle(snapshot())
        cycle.phase = bl.DRAIN
        cycle.since = 0
        with self.assertRaisesRegex(ValueError, "Remove load"):
            cycle.step(reading(ma=-2000, mv=12000, vok=True, status=5), 60)
        cycle.phase = bl.EMPTY
        cycle.last = None
        with self.assertRaisesRegex(ValueError, "suspect"):
            cycle.step(reading(status=6, rest=True, qmax=13379), 18000)

    def test_impossibly_short_discharge_cannot_pass(self):
        cycle = bl.Cycle(snapshot())
        cycle.phase = bl.DRAIN
        cycle.since = 0
        cycle.step(reading(status=5, ma=-2000, vok=True, mv=12060), 60)
        with self.assertRaisesRegex(ValueError, "throughput"):
            cycle.step(reading(status=5, mv=12200), 65)

    def test_observed_transition_export_needs_changed_resistance_data(self):
        def sequence():
            yield reading(ma=1500, vok=True)
            yield reading(ma=200, fc=True)
            for _ in range(1441):
                yield reading(rest=True, status=5)
            for _ in range(3600):
                yield reading(status=5, ma=-2000, vok=True)
            yield reading(status=5, ma=-2000, vok=True, mv=12060)
            for _ in range(3601):
                yield reading(status=6, rest=True)

        # Check the real monitor transitions without a disk write at each tick.
        record = bl.record

        def sparse(folder, phase, *args, **kwargs):
            if phase in (bl.COMPLETE, bl.LEARNED) or phase.startswith(
                "Monitor stopped"
            ):
                record(folder, phase, *args, **kwargs)

        with patch.object(bl, "record", sparse):
            for changed in (False, True):
                gauge = Mock()
                after = snapshot(status=6, rest=True)
                if changed:
                    after["blocks"]["88"] = "ff550012"
                gauge.snapshot.side_effect = [snapshot(), after]
                gauge.read.side_effect = sequence()
                bl.save(
                    self.root / "reference.json",
                    dict(
                        at=self.now,
                        within_tolerance=True,
                        cc_gain_delta="1234567812345678",
                    ),
                )
                if not changed:
                    with self.assertRaisesRegex(ValueError, "resistance"):
                        bl.monitor(gauge, self.root)
                    with self.assertRaises(ValueError):
                        bl.export(self.root)
                else:
                    bl.monitor(gauge, self.root)
                    bl.export(self.root)
                    with zipfile.ZipFile(next(self.root.glob("*.zip"))) as z:
                        self.assertIn("after.json", z.namelist())
                        self.assertIn("measurements.jsonl", z.namelist())
