import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from measure_pi import MIB, UNITS, measure


class Measure(unittest.TestCase):
    def test_includes_user_service_and_swap_deltas(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "cgroup.controllers").touch()
            group = root / "user.slice" / "app.slice" / UNITS[1]
            group.mkdir(parents=True)
            (group / "cgroup.events").write_text("populated 1")
            now = [0]

            def step(elapsed):
                now[0] += elapsed
                i = int(now[0])
                (root / "meminfo").write_text(
                    f"MemTotal: 524288 kB\nMemAvailable: {1024 * (200 - i)} kB\n"
                    "SwapTotal: 16384 kB\nSwapFree: 8192 kB\n"
                )
                (root / "vmstat").write_text(f"pswpin 12\npswpout {27 + i}\n")
                (group / "memory.current").write_text(str((54 + i) * MIB))
                (group / "memory.stat").write_text(
                    f"anon {(30 + i) * MIB}\nfile {(20 - i) * MIB}\nshmem {4 * MIB}\n"
                )
                (group / "memory.events").write_text("oom_kill 3")
                (group / "cpu.stat").write_text(f"usage_usec {1000 + 250000 * i}")

            step(0)
            data = measure(2, root, root, lambda: now[0], step)
            self.assertEqual(data["units_missing_at_start"], [UNITS[0]])
            self.assertEqual(data["swap_out_pages"], 2)
            self.assertEqual(data["swap_in_pages"], 0)
            self.assertEqual(data["min_available_mib"], 198)
            self.assertEqual(data["max_swap_used_mib"], 8)
            (unit,) = data["service_groups"].values()
            self.assertEqual(unit["max_sampled_mib"], 56)
            self.assertEqual(unit["mean_sampled_mib"], 55)
            self.assertEqual(unit["max_sampled_anon_mib"], 32)
            self.assertEqual(unit["max_sampled_file_mib"], 20)
            self.assertEqual(unit["max_sampled_shmem_mib"], 4)
            self.assertEqual(unit["mean_cpu_pct_one_core"], 25)
            self.assertEqual(unit["oom_kills"], 0)

            (group / "memory.stat").unlink()
            def advance(seconds):
                now[0] += seconds

            data = measure(1, root, root, lambda: now[0], advance)
            (unit,) = data["service_groups"].values()
            self.assertTrue(unit["memory_breakdown_incomplete"])
            self.assertNotIn("max_sampled_anon_mib", unit)
            self.assertEqual(unit["mean_sampled_mib"], 56)

    def test_missing_counters_are_not_reported_as_zero(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(RuntimeError):
                measure(1, root=Path(directory))
