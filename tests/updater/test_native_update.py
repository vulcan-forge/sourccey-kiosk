"""Exercise native host fencing without starting systemd or opening devices."""

import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy"))
import update_host
import updater


class NativeUpdate(unittest.TestCase):
    def setUp(self):
        self.request = self.enterContext(patch.object(update_host, "request"))
        self.runner = Mock(return_value=Mock(stdout="15\n"))
        self.host = update_host.UpdateHost(self.runner)
        self.controllers = [("15", "sourccey-host")]
        self.live = {
            "protocol": 1,
            "runtime": {"implementation": "native", "version": "0.1.0"},
            "mode": "observe",
            "epoch": "start",
            "sample": {"pid": 15, "control": {"actions_enabled": False}},
        }

    def test_native_handoff_fences_before_stopping_and_never_arms(self):
        self.request.side_effect = [
            self.live,
            {"paused": True},
            FileNotFoundError(),
            self.live,
        ]
        self.host.pause(self.controllers)
        self.assertTrue(self.host.paused)
        self.assertEqual(
            self.request.call_args_list,
            [call("status"), call("pause_update", epoch="start")],
        )
        with (
            patch.object(update_host.time, "sleep"),
            patch.object(update_host, "missing_hardware", return_value=[]),
        ):
            self.assertEqual(self.host.restore(), "")
        self.assertEqual(
            self.runner.call_args_list[-2:],
            [
                call(["systemctl", op, "sourccey-host.service"])
                for op in ("stop", "start")
            ],
        )
        self.assertEqual(
            self.request.call_args_list[2:], [call("status"), call("status")]
        )

    def test_active_or_foreign_process_cannot_be_stopped(self):
        for key, value in (
            ("drivers", {"left": "cloud"}),
            ("actions_enabled", True),
            ("owner", "lan"),
        ):
            control = self.live["sample"]["control"]
            self.request.return_value = self.live
            with (
                patch.dict(control, {key: value}),
                self.assertRaises(update_host.HostBusy),
            ):
                self.host.pause(self.controllers)
        with self.assertRaises(update_host.HostBusy):
            self.host.pause(self.controllers + [("20", "sourccey-host")])
        self.runner.assert_not_called()
        self.runner.return_value.stdout = "16"
        with self.assertRaises(update_host.HostBusy):
            self.host.pause(self.controllers)
        self.assertFalse(self.host.paused)
        self.assertEqual(self.runner.call_count, 1)

    def test_refused_pause_never_stops_service(self):
        self.request.side_effect = [self.live, {"paused": False}]
        with self.assertRaises(update_host.HostBusy):
            self.host.pause(self.controllers)
        self.assertFalse(self.host.paused)
        self.assertEqual(self.runner.call_count, 1)

    def test_signed_metadata_mismatch_restores_previous_host_via_rollback(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            spec = root / "runtime.json"
            current = {
                "implementation": "native",
                "version": "0.1.0",
                "protocol_version": 3,
            }
            spec.write_text(json.dumps(current))
            prior = {
                "version": "1.0.0",
                "package": {"deb_version": "1.0.0"},
                "source": {"runtime": current},
            }
            target = {
                "version": "1.1.0",
                "package": {"deb_version": "1.1.0"},
                "source": {"runtime": dict(current, version="0.2.0")},
            }
            device = updater.Updater(
                config=root / "updater.json",
                proc=root / "proc",
                state=root / "state",
                runner=self.runner,
                public=root / "public",
            )
            device.proc.mkdir()
            (device.state / "installed").mkdir(parents=True)
            staged = device.state / "ready"
            staged.mkdir()
            deb = root / "package.deb"
            deb.write_bytes(b"fixture")
            device.user = Mock(return_value=Mock(pw_name="pi"))
            device.installed_version = Mock(side_effect=["1.1.0", "1.0.0"])
            device.restart_and_wait = Mock()
            with (
                patch.object(updater, "read_manifest", side_effect=[target, prior]),
                patch.object(updater, "verify_package", return_value=deb),
                self.assertRaises(updater.RolledBackError),
            ):
                # The test runner deliberately leaves the old runtime metadata
                # in place. Activation must reject it before restarting the UI.
                device._activate(staged, target, prior)
            starts = [
                c.args[0]
                for c in self.runner.call_args_list
                if "--activate-host" in c.args[0]
            ]
            self.assertEqual(len(starts), 2)
            self.assertEqual(starts[0][-2:], ["--activate-host", "pi"])
            device.restart_and_wait.assert_called_once_with("1.0.0")
            self.assertFalse((device.state / "transaction.json").exists())
