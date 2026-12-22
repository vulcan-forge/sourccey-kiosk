import hashlib
import importlib.util
import io
import json
import sqlite3
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import MagicMock, Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy"))
import battery_setup as battery
import provision
import runtime_setup

spec = importlib.util.spec_from_file_location(
    "battery_cli", Path(__file__).resolve().parents[2] / "setup/battery.py"
)
cli = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cli)


class Commission(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.image = self.root / battery.IMAGE
        self.image.write_bytes(b"fixture")
        self.flash = Mock()
        self.flash.__file__ = str(self.root / "flash.py")
        golden = Mock(flash_bq34z100=self.flash)
        modules = patch.dict(sys.modules, {battery.PACKAGE + ".golden": golden})
        modules.start()
        self.addCleanup(modules.stop)
        checksum = patch.object(
            battery, "IMAGE_SHA256", hashlib.sha256(b"fixture").hexdigest()
        )
        checksum.start()
        self.addCleanup(checksum.stop)

    def test_setup_catches_driver_using_removed_bus_method_without_opening_ports(self):
        class Bus:
            def __init__(self):
                raise AssertionError("Must not open hardware")

            def set_half_turn_homings(self):
                pass

            def sync_read(self):
                pass

        class LegacyCalibrator:
            def __init__(self, arm):
                self.bus = arm.bus

            def default_calibrate(self):
                return self.bus.set_position_homings({"shoulder_lift": 3800})

        with self.assertRaisesRegex(AttributeError, "set_position_homings"):
            runtime_setup.check_arm_homing(Bus, LegacyCalibrator)

    def test_setup_rejects_uncentered_shoulder_even_when_homing_succeeds(self):
        from types import SimpleNamespace

        class Bus:
            def operation(self, *args, **kwargs):
                pass

            set_half_turn_homings = sync_read = write = write_calibration = operation

        class Unprotected:
            def __init__(self, arm):
                self.bus = arm.bus
                self.is_right = arm.config.orientation == "right"

            def default_calibrate(self):
                offset = -296 if self.is_right else 296
                self.bus.write(
                    "Homing_Offset", "shoulder_lift", offset, normalize=False
                )
                result = {
                    "shoulder_lift": SimpleNamespace(
                        homing_offset=offset,
                        drive_mode=int(not self.is_right),
                        **self._load_default_calibration()["shoulder_lift"],
                    )
                }
                self.bus.write_calibration(result)
                return result

        with self.assertRaisesRegex(RuntimeError, "Incompatible Sourccey shoulder"):
            runtime_setup.check_arm_homing(Bus, Unprotected)

    def test_live_factory_state_is_checked_twice_then_verified(self):
        identity = dict(device_type="0x0100", fw_version="0x0201", chem_id="0x0107")
        for status in ("0x00", "0x04"):
            self.flash.reset_mock()
            states = [identity, {"value": status}] * 2
            states += [dict(identity, chem_id="0x4203"), {"value": "0x06"}]
            with patch.object(battery, "read", side_effect=states) as read:
                battery.commission()
                self.assertEqual(read.call_count, 6)
            calls = self.flash.run_flashstream_file.call_args_list
            self.assertEqual([c.kwargs["dry_run"] for c in calls], [True, False])
            self.assertTrue(all(c.kwargs["strict_compare"] for c in calls))
            self.assertTrue(all(c.kwargs["fs_file"] == self.image for c in calls))

    def test_preserves_learned_unknown_and_unreadable_gauges(self):
        for state in [(0x4203, 6), (0x0107, 6), (0x4203, 4), (0x0107, 5), (0, 0)]:
            with patch.object(battery, "gauge_state", return_value=state):
                battery.commission()
        for info in [
            {},
            {"device_type": "0x0100", "fw_version": "0x0200"},
            {"device_type": "0x9999"},
        ]:
            with patch.object(battery, "read", return_value=info):
                battery.commission()
        self.flash.run_flashstream_file.assert_not_called()

    def test_bad_image_or_changed_gauge_never_written(self):
        with patch.object(battery, "gauge_state", side_effect=[(263, 0), (263, 4)]):
            with self.assertRaises(ValueError):
                battery.commission()
        self.assertTrue(self.flash.run_flashstream_file.call_args.kwargs["dry_run"])
        self.image.write_bytes(b"bad")
        with patch.object(battery, "gauge_state", return_value=(263, 0)):
            with self.assertRaises(ValueError):
                battery.commission()
        self.flash.run_flashstream_file.assert_called_once()

    def test_failed_verification_is_fatal_without_retry(self):
        with patch.object(battery, "gauge_state", return_value=(263, 0)):
            with self.assertRaises(RuntimeError):
                battery.commission()
        self.assertEqual(self.flash.run_flashstream_file.call_count, 2)

    def test_uses_installed_interpreter_as_kiosk_login(self):
        python = "/home/sourccey/.local/share/sourccey/78da7de78b1fb9ab/bin/python"
        with (
            patch.object(Path, "exists", return_value=True),
            patch.object(
                Path, "read_text", return_value=f"Environment=KIOSK_PYTHON={python}\n"
            ),
            patch.object(provision.subprocess, "run") as run,
        ):
            provision.commission_battery("sourccey", Mock())
        self.assertEqual(
            run.call_args.args[0],
            ["runuser", "-u", "sourccey", "--", python, "-I", "-", "--commission"],
        )
        code = compile(run.call_args.kwargs["input"], "battery_setup.py", "exec")
        gauge = Mock()
        gauge.read_df_block.side_effect = lambda cls, _: {
            82: bytes.fromhex("3443001706"),
            64: bytes.fromhex("00000001"),
            104: bytes(8),
        }[cls]
        bus = Mock()
        bus.read_byte_data.return_value = 1
        bus.read_word_data.return_value = 10000
        adapter = Mock()
        adapter.SMBus.return_value = MagicMock()
        adapter.SMBus.return_value.__enter__.return_value = bus
        with (
            patch.dict(
                sys.modules,
                {
                    battery.CONFIG: Mock(BQ34Z100R2=Mock(return_value=gauge)),
                    "smbus2": adapter,
                },
            ),
            patch.object(sys, "argv", run.call_args.args[0][-2:]),
            patch.object(
                battery.subprocess,
                "check_output",
                side_effect=[
                    '{"device_type":"0x0100","fw_version":"0x0201","chem_id":"0x4203"}',
                    '{"value":"0x06"}',
                ],
            ) as read,
        ):
            with self.assertRaises(SystemExit) as warning:
                exec(code, {"__name__": "__main__"})
            self.assertEqual(warning.exception.code, 21)
        self.assertEqual(read.call_count, 2)
        self.flash.run_flashstream_file.assert_not_called()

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
            patch.object(battery, "reflash") as flash,
        ):
            cli.main(["learn"])
            survey.assert_called_once_with(host, self.root)
            stopped.assert_not_called()
            direct.assert_not_called()
            flash.assert_not_called()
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
        unit.write_text(f"User=kiosk\nEnvironment=KIOSK_PYTHON={sys.executable}\n")
        with (
            patch.object(cli, "UNIT", unit),
            patch.object(cli, "LOCK", lock),
            patch.object(cli.os, "geteuid", return_value=1000),
            patch.object(cli.pwd, "getpwuid", return_value=Mock(pw_name="kiosk")),
            patch.object(cli.subprocess, "check_output", return_value="active"),
            patch.object(cli.learning, "Gauge") as direct,
            patch.object(battery, "reflash") as flash,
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
            flash.assert_not_called()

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
        client.sendall.assert_called_once_with(b'{"op":"status"}\n')
        self.assertIn("Unreliable charge estimate", output.getvalue())
        self.assertIn("0x0107", output.getvalue())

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

    def test_reflash_requires_explicit_mode(self):
        with (
            patch.object(battery, "reflash") as flash,
            patch.object(sys, "stderr", io.StringIO()),
        ):
            for args in [
                [],
                ["--firmware"],
                ["--confirm"],
                ["--dry-run", "--confirm-goldenmate"],
            ]:
                with self.assertRaises(SystemExit):
                    cli.main(["reflash", *args])
        flash.assert_not_called()

    def test_refuses_active_host(self):
        with patch.object(cli.subprocess, "check_output", return_value="active\n"):
            with self.assertRaisesRegex(ValueError, "Stop the robot host"):
                cli.require_stopped()

    def test_manual_dry_runs_only_parse_selected_image(self):
        firmware = self.root / battery.FIRMWARE
        firmware.write_bytes(b"firmware")
        with patch.object(
            battery, "FIRMWARE_SHA256", hashlib.sha256(b"firmware").hexdigest()
        ):
            for full in (False, True):
                self.flash.reset_mock()
                battery.reflash(battery.LEARNED, firmware=full, dry_run=True)
                self.flash.run_flashstream_file.assert_called_once_with(
                    fs_file=firmware if full else self.image,
                    bus=1,
                    dry_run=True,
                    strict_compare=True,
                )

    def test_manual_firmware_restore_verifies_result(self):
        firmware = self.root / battery.FIRMWARE
        firmware.write_bytes(b"firmware")
        with (
            patch.object(
                battery, "FIRMWARE_SHA256", hashlib.sha256(b"firmware").hexdigest()
            ),
            patch.object(battery, "gauge_state", return_value=battery.LEARNED) as state,
        ):
            battery.reflash(battery.LEARNED, firmware=True)
        self.assertEqual(state.call_count, 2)
        calls = self.flash.run_flashstream_file.call_args_list
        self.assertEqual([c.kwargs["dry_run"] for c in calls], [True, False])
        self.assertTrue(all(c.kwargs["fs_file"] == firmware for c in calls))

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

    def test_cached_imu_probe_repairs_as_login_and_rechecks(self):
        with (
            patch.object(
                runtime_setup.subprocess,
                "run",
                side_effect=[Mock(returncode=1), Mock(), Mock(), Mock()],
            ) as run,
            patch.object(
                runtime_setup.subprocess, "check_output", return_value="/home/pi/uv"
            ),
        ):
            runtime_setup.ensure_imu("pi", "/venv/bin/python")
        commands = [call.args[0] for call in run.call_args_list]
        self.assertEqual(commands[0], commands[2])
        self.assertIn("import gpiod, board", commands[0][-1])
        self.assertIn("gpiod==2.3.0", commands[1])
        self.assertTrue(
            all(cmd[:4] == ["runuser", "-u", "pi", "--"] for cmd in commands)
        )
        self.assertIn("check", commands[3])

    def test_healthy_imu_requires_no_package_install(self):
        with patch.object(
            runtime_setup.subprocess, "run", return_value=Mock(returncode=0)
        ) as run:
            runtime_setup.ensure_imu("pi", "/venv/bin/python")
        run.assert_called_once()
        self.assertEqual(
            run.call_args.kwargs["stdin"], runtime_setup.subprocess.DEVNULL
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
