import importlib.util
import io
import json
import sqlite3
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy"))
import battery_setup as battery
import provision
import runtime_setup

spec = importlib.util.spec_from_file_location(
    "battery_cli", Path(__file__).resolve().parents[2] / "setup/battery.py"
)
cli = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cli)


class GaugeBus:
    """Allow only identification queries and temporary page selectors."""

    def __init__(self):
        self.command = None
        self.page = None
        self.index = None
        self.closed = False
        self.identity = {0: 1, 1: 0x0100, 2: 0x0201, 8: 0x4203}
        self.words = {
            4: 9000,
            6: 10000,
            8: 13000,
            10: 65536 - 2000,
            12: 2982,
            14: 0x280,
            44: 10,
            60: 10000,
            104: 9000,
            106: 10000,
        }
        self.status = 6
        self.corrupt = False
        self.scale = 1

    def close(self):
        self.closed = True

    def write_word_data(self, address, reg, value):
        if (address, reg) != (0x55, 0) or value not in self.identity:
            raise AssertionError("Unexpected gauge command")
        self.command = value

    def write_byte_data(self, address, reg, value):
        if address != 0x55:
            raise AssertionError("Unexpected address")
        if reg == 0x3E:
            self.page = value
        elif reg == 0x3F:
            self.index = value
        elif (reg, value) != (0x61, 0):
            raise AssertionError("Unexpected persistent write")

    def read_word_data(self, address, reg):
        if address != 0x55:
            raise AssertionError("Unexpected address")
        return self.identity[self.command] if reg == 0 else self.words[reg]

    def read_byte_data(self, address, reg):
        if address != 0x55:
            raise AssertionError("Unexpected address")
        if reg == 0x60:
            return ((255 - sum(self.block)) & 255) ^ int(self.corrupt)
        return {2: 90, 3: 2, 0x20: 1, 0x21: self.scale}[reg]

    def read_i2c_block_data(self, address, reg, length):
        if (address, reg, length) != (0x55, 0x40, 32):
            raise AssertionError("Invalid data window")
        self.block = [0x27, 0x10, self.index, self.page, self.status] + [0] * 27
        return self.block


class Commission(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.bus = GaugeBus()
        self.adapter = Mock()
        self.adapter.SMBus.return_value = self.bus
        self.enterContext(patch.dict(sys.modules, {"smbus": self.adapter}))
        self.enterContext(patch.object(battery.time, "sleep"))

    def test_identified_learned_gauge_read_only(self):
        self.assertTrue(battery.commission())
        self.assertTrue(self.bus.closed)
        self.assertTrue(battery.check_capacities())
        with redirect_stdout(io.StringIO()) as out:
            battery.diagnose()
        self.assertIn('"current_a": -2.0', out.getvalue())
        self.assertIn('"voltage": 13.0', out.getvalue())
        self.assertIn("Update Status 0x06", out.getvalue())

    def test_factory_incomplete_and_unknown_chemistry_are_unchanged(self):
        for chem, status in [*battery.FACTORY, (0x4203, 5), (0x1212, 6)]:
            self.bus.identity[8] = chem
            self.bus.status = status
            self.assertFalse(battery.commission())

    def test_unsupported_identity_and_sealed_gauges_do_not_select_pages(self):
        for key, value in [(1, 0), (2, 0), (0, 0x2000)]:
            with patch.dict(self.bus.identity, {key: value}):
                self.assertFalse(battery.commission())
                self.assertIsNone(self.bus.page)
        self.adapter.SMBus.side_effect = OSError("no gauge")
        self.assertFalse(battery.commission())

    def test_corrupt_data_and_non_read_commands_are_refused(self):
        with battery.reader() as gauge:
            with self.assertRaises(ValueError):
                gauge.control(0x41)
            with self.assertRaises(ValueError):
                gauge.read_df_block(82, 1)
        self.bus.corrupt = True
        self.assertFalse(battery.commission())
        with self.assertRaisesRegex(ValueError, "checksum"):
            cli.learning.Gauge().snapshot()

    def test_bench_reader_uses_signed_measurements_and_rechecks_identity(self):
        gauge = cli.learning.Gauge()
        data = gauge.snapshot()
        sample = data["sample"]
        self.assertEqual(sample["ma"], -2000)
        self.assertEqual(sample["mv"], 13000)
        self.assertTrue(sample["fc"] and sample["rest"] and sample["qen"])
        self.assertEqual(sample["status"], 6)
        self.assertNotEqual(data["blocks"]["80"], data["blocks"]["80.1"])
        self.bus.scale = 2
        with self.assertRaisesRegex(ValueError, "scaling"):
            gauge.read()
        self.bus.identity[8] = 0x107
        with self.assertRaisesRegex(ValueError, "chemistry"):
            gauge.read()

    def test_installer_executes_standalone_as_unprivileged_system_python(self):
        with (
            patch.object(Path, "exists", return_value=True),
            patch.object(provision.subprocess, "run") as run,
        ):
            provision.commission_battery("sourccey", Mock())
        self.assertEqual(
            run.call_args.args[0],
            [
                "runuser",
                "-u",
                "sourccey",
                "--",
                "/usr/bin/python3",
                "-I",
                "-",
                "--commission",
            ],
        )
        code = compile(run.call_args.kwargs["input"], "battery_setup.py", "exec")
        with patch.object(sys, "argv", ["-", "--commission"]):
            exec(code, {"__name__": "__main__"})
            self.bus.words[6] = 19000
            with self.assertRaises(SystemExit) as warning:
                exec(code, {"__name__": "__main__"})
            self.assertEqual(warning.exception.code, 21)
            self.bus.corrupt = True
            with self.assertRaises(SystemExit) as skipped:
                exec(code, {"__name__": "__main__"})
            self.assertEqual(skipped.exception.code, 20)

    def test_native_probe_rejects_unsupported_protocol_before_staging(self):
        (self.root / "robot").mkdir()
        (self.root / "robot/runtime.json").write_text(
            json.dumps(
                dict(implementation="native", protocol_version=2, version="1.0.0")
            )
        )
        with (
            patch.object(runtime_setup, "HERE", self.root),
            patch.object(runtime_setup, "account_home", return_value=self.root),
            patch.object(runtime_setup.subprocess, "run") as run,
            patch.object(runtime_setup.tempfile, "NamedTemporaryFile") as stage,
            self.assertRaisesRegex(ValueError, "metadata"),
        ):
            runtime_setup.activate_host("kiosk")
        stage.assert_not_called()
        run.assert_not_called()

    def test_usb_speaker_migrates_only_unmodified_defaults(self):
        path = self.root / "events.json"
        runtime_setup.configure_audio(path, self.root, self.root)
        self.assertEqual(
            json.loads(path.read_text())["speaker_devices"]["speaker"], "default"
        )
        card = self.root / "card2"
        card.mkdir()
        (card / "usbid").write_text("0c76:1203")
        (card / "id").write_text("Device")
        runtime_setup.configure_audio(path, self.root, self.root)
        profile = json.loads(path.read_text())
        self.assertEqual(
            profile["speaker_devices"]["speaker"], "plughw:CARD=Device,DEV=0"
        )
        self.assertEqual(
            profile["microphone_devices"], {"microphone": "plughw:CARD=Device,DEV=0"}
        )
        profile["microphone_devices"] = {"microphone": "default"}
        path.write_text(json.dumps(profile))
        runtime_setup.configure_audio(path, self.root, self.root)
        self.assertEqual(
            json.loads(path.read_text())["microphone_devices"]["microphone"],
            "plughw:CARD=Device,DEV=0",
        )
        self.assertEqual(profile["mixer_control"], "Speaker")
        path.write_text('{"enabled":false}')
        runtime_setup.configure_audio(path, self.root, self.root)
        self.assertEqual(json.loads(path.read_text()), {"enabled": False})

    def test_survey_via_cli_keeps_the_host_in_charge(self):
        with (
            patch.object(cli.sys.stdin, "isatty", return_value=True),
            patch.object(cli, "host_status") as host,
            patch.object(cli.learning, "ROOT", self.root),
            patch.object(cli.learning, "survey") as survey,
            patch.object(cli.learning, "Gauge") as direct,
            patch.object(cli, "require_stopped") as stopped,
        ):
            cli.main(["learn"])
            survey.assert_called_once_with(host, self.root)
            stopped.assert_not_called()
            direct.assert_not_called()
            with self.assertRaises(ValueError):
                cli.main(["export"])
            with (
                patch.object(cli.sys.stdin, "isatty", return_value=False),
                self.assertRaises(ValueError),
            ):
                cli.main(["learn"])

    def test_bench_commands_require_stopped_host_and_lock(self):
        lock = self.root / "motion.lock"
        lock.touch()
        unit = self.root / "account.conf"
        unit.write_text("[Service]\nUser=kiosk\n")
        with (
            patch.object(cli, "UNIT", unit),
            patch.object(cli, "LOCK", lock),
            patch.object(cli.os, "geteuid", return_value=1000),
            patch.object(cli.pwd, "getpwuid", return_value=Mock(pw_name="kiosk")),
            patch.object(cli.subprocess, "check_output", return_value="active"),
            patch.object(cli.learning, "Gauge") as direct,
        ):
            for argv in (
                ["learn", "--bench"],
                ["backup"],
                ["calibrate", "--reference-ma=-2000", "--reference-mv=13000"],
            ):
                with self.assertRaisesRegex(ValueError, "Stop the robot host"):
                    cli.main(argv)
            with cli.motion_lock(lock), self.assertRaises(cli.UpdateError):
                cli.main(["learn", "--bench"])
            direct.assert_not_called()

    def test_live_status_does_not_open_gauge(self):
        with (
            patch.object(cli.socket, "AF_UNIX", 1, create=True),
            patch.object(cli.socket, "socket") as socket,
            patch.object(battery, "gauge_state") as gauge,
            redirect_stdout(io.StringIO()) as output,
        ):
            client = socket.return_value.__enter__.return_value
            client.makefile.return_value.readline.return_value = json.dumps(
                {
                    "data": {
                        "sample": {
                            "battery": {
                                "chem_id": 263,
                                "voltage": 0.748,
                                "max_error": 100,
                            }
                        }
                    }
                }
            )
            cli.main([])
        gauge.assert_not_called()
        self.adapter.SMBus.assert_not_called()
        client.sendall.assert_called_once_with(b'{"op":"status"}\n')
        self.assertIn("Unreliable charge estimate", output.getvalue())
        self.assertIn("0x0107", output.getvalue())

    def test_direct_diagnostics_bind_to_the_installed_account_and_require_lock(self):
        unit = self.root / "account.conf"
        unit.write_text("[Service]\nUser=kiosk\n")
        lock = self.root / "motion.lock"
        with (
            patch.object(cli, "UNIT", unit),
            patch.object(cli, "LOCK", lock),
            patch.object(cli.os, "geteuid", return_value=0) as uid,
            patch.object(
                cli.pwd, "getpwuid", return_value=Mock(pw_name="other")
            ) as user,
            patch.object(cli.subprocess, "check_output", return_value="inactive"),
            redirect_stdout(io.StringIO()) as output,
        ):
            with self.assertRaisesRegex(ValueError, "without sudo"):
                cli.main(["diagnose"])
            uid.return_value = 1000
            with self.assertRaisesRegex(ValueError, "without sudo"):
                cli.main(["diagnose"])
            user.return_value.pw_name = "kiosk"
            with self.assertRaisesRegex(ValueError, "lock unavailable"):
                cli.main(["diagnose"])
            self.adapter.SMBus.assert_not_called()
            lock.touch()
            cli.main(["diagnose"])
            self.assertIn("0x4203", output.getvalue())
            self.assertTrue(self.bus.closed)

    def test_capacity_diagnostics_separate_design_and_filtered_estimates(self):
        bus, gauge = Mock(), Mock()
        bus.read_byte_data.return_value = 1
        bus.read_word_data.side_effect = lambda _, reg: {
            60: 10000,
            4: 19101,
            6: 19101,
            104: 12091,
            106: 12807,
            44: 23,
        }[reg]
        gauge.read_df_block.side_effect = lambda cls, _: {
            82: bytes.fromhex("3443001706"),
            64: bytes.fromhex("00000001"),
            104: bytes.fromhex("7f71205c940898c0"),
        }[cls]
        result = battery.capacity_diagnostics(gauge, bus)
        self.assertEqual(result["qmax_mah"], 13379)
        self.assertEqual(result["design_mah"], 10000)
        self.assertTrue(result["smoothing_enabled"])
        self.assertEqual(result["unfiltered_full_charge_mah"], 12807)
        self.assertEqual(result["full_charge_mah"], 19101)
        bus.write_word_data.assert_not_called()
        gauge.write_df_block.assert_not_called()
        self.assertTrue(battery.capacity_warning({"max_capacity_ah": 19.101}))
        self.assertFalse(battery.capacity_warning({"max_capacity_ah": 10.1}))

    def test_legacy_reflash_is_disabled_even_with_confirmation(self):
        with patch.object(sys, "stderr", io.StringIO()) as output:
            for args in ([], ["--firmware"], ["--confirm-goldenmate"], ["--dry-run"]):
                with self.assertRaises(SystemExit):
                    cli.main(["reflash", *args])
        self.assertIn("flashing is unavailable", output.getvalue())
        self.adapter.SMBus.assert_not_called()

    def test_refuses_active_host(self):
        with patch.object(cli.subprocess, "check_output", return_value="active\n"):
            with self.assertRaisesRegex(ValueError, "Stop the robot host"):
                cli.require_stopped()

    def test_audio_mapping_uses_unique_matching_adapter(self):
        path = self.root / "events.json"
        for number, usb in [(0, "0c76:1203"), (1, "0c76:1203"), (2, "1234:abcd")]:
            card = self.root / f"card{number}"
            card.mkdir()
            (card / "usbid").write_text(usb)
            (card / "id").write_text(f"Device_{number}")
        runtime_setup.configure_audio(path, self.root, self.root)
        self.assertEqual(
            json.loads(path.read_text())["speaker_devices"]["speaker"], "default"
        )
        (self.root / "card0/usbid").unlink()
        runtime_setup.configure_audio(path, self.root, self.root)
        profile = json.loads(path.read_text())
        self.assertEqual(profile["mixer_card"], "Device_1")
        self.assertEqual(
            profile["microphone_devices"]["microphone"], "plughw:CARD=Device_1,DEV=0"
        )

    def test_default_audio_enabled_but_reinstall_preserves_switches(self):
        path = self.root / "events.json"
        runtime_setup.configure_audio(path, self.root, self.root)
        profile = json.loads(path.read_text())
        runtime_setup.seed_audio_preferences(profile, self.root)
        db = sqlite3.connect(profile["ledger_path"])
        self.addCleanup(db.close)
        query = "SELECT direction, enabled FROM audio_preferences"
        self.assertEqual(dict(db.execute(query)), {"microphone": 1, "playback": 1})
        with db:
            db.execute(
                "UPDATE audio_preferences SET enabled=0 WHERE direction='microphone'"
            )
        runtime_setup.seed_audio_preferences(profile, self.root)
        self.assertEqual(dict(db.execute(query)), {"microphone": 0, "playback": 1})

    def test_audio_defaults_respect_profile_restrictions(self):
        path = self.root / "events.json"
        runtime_setup.configure_audio(path, self.root, self.root)
        profile = json.loads(path.read_text())
        runtime_setup.seed_audio_preferences(dict(profile, enabled=False), self.root)
        self.assertFalse(Path(profile["ledger_path"]).exists())
        runtime_setup.seed_audio_preferences(
            dict(profile, microphone_allowed=False), self.root
        )
        db = sqlite3.connect(profile["ledger_path"])
        self.addCleanup(db.close)
        self.assertEqual(
            list(db.execute("SELECT direction, enabled FROM audio_preferences")),
            [("playback", 1)],
        )
