import contextlib
import io
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "debug"))
import bq34z100 as bench


class BenchTests(unittest.TestCase):
    def test_pinned_images_parse_offline(self):
        with patch.object(bench.flash, "_open_bus") as bus, contextlib.redirect_stdout(io.StringIO()):
            for profile in ("df", "bq"):
                bench.main(["flash", "--profile", profile])
                bench.main(["flash", "--profile", profile, "--dry-run"])
        bus.assert_not_called()

    def test_corrupt_image_never_reaches_flashstream(self):
        with (patch.object(Path, "read_bytes", return_value=b"bad"),
              patch.object(bench.flash, "run_flashstream_file") as program,
              self.assertRaisesRegex(ValueError, "checksum")):
            bench.flash_profile("df", True)
        program.assert_not_called()

    def test_protect_existing_profile_and_require_same_device_state(self):
        with (patch.object(bench.cli, "exclusive_gauge", contextlib.nullcontext),
              patch.object(bench.cli.battery, "gauge_state", return_value=(0x4203, 6)),
              patch.object(bench.flash, "_open_bus") as bus, contextlib.redirect_stdout(io.StringIO())):
            for profile in ("df", "bq"):
                with self.assertRaisesRegex(ValueError, "Preserving"):
                    bench.flash_profile(profile, True)
            bus.assert_not_called()
        for state in ((0x0107, 5), (0x4203, 5), (0xffff, 0)):
            with self.assertRaisesRegex(ValueError, "Preserving"):
                bench.confirm("configure", state)
        with (patch.object(sys.stdin, "isatty", return_value=True),
              patch("builtins.input", return_value="flash df GoldenMate 4S 10Ah"),
              patch.object(bench.cli, "require_stopped"),
              patch.object(bench.cli.battery, "gauge_state", return_value=(0x4203, 6)),
              self.assertRaisesRegex(ValueError, "changed")):
            bench.confirm("flash df", (0x0107, 0))

    def test_setup_defaults_to_read_only(self):
        with (patch.object(bench.cli, "exclusive_gauge", contextlib.nullcontext),
              patch.object(bench.cli.battery, "gauge_state", return_value=(0x4203, 6)),
              patch.object(bench.configure, "cmd_setup_4s_lifepo4") as setup):
            bench.main(["configure"])
            args = setup.call_args.args[1]
            self.assertTrue(args.dry_run)
            self.assertFalse(args.default_unseal)
            self.assertEqual((args.series_cells, args.design_capacity_mah), (4, 10000))

    def test_charge_conflict_never_prints_charging(self):
        with contextlib.redirect_stdout(io.StringIO()) as output:
            bench.cli.battery.report({"charge_conflict": True, "current_a": 0.02, "voltage": 13.9})
        self.assertIn("conflict", output.getvalue())
        self.assertNotIn("Charging", output.getvalue())
