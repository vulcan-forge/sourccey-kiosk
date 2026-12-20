import hashlib
import importlib.util
import io
import json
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
        with (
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
            exec(code, {"__name__": "__main__"})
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
        self.assertEqual(profile["mixer_control"], "Speaker")
        path.write_text('{"enabled":false}')
        runtime_setup.configure_audio(path, self.root, self.root)
        self.assertEqual(json.loads(path.read_text()), {"enabled": False})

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
