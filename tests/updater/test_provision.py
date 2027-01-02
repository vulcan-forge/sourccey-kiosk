"""First-install and repeat provisioning without access to live hardware."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy"))
import hardware_setup
import provision
import runtime_setup
from progress import Progress


class Provisioning(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def test_enable_i2c_only_if_module_does_not_expose_bus(self):
        for available in ("already", "modprobe", "dtparam"):
            bus = self.root / available
            if available == "already":
                bus.touch()

            def load(command, **kwargs):
                if command[0] == available:
                    bus.touch()

            with (
                self.subTest(available=available),
                patch.object(hardware_setup.shutil, "which", return_value=True),
                patch.object(subprocess, "run", side_effect=load) as run,
            ):
                hardware_setup.activate_devices(bus)
            commands = [list(c.args[0]) for c in run.call_args_list]
            self.assertEqual(
                ["modprobe", "i2c-dev"] in commands, available != "already"
            )
            self.assertEqual(
                ["dtparam", "i2c_arm=on"] in commands, available == "dtparam"
            )
            self.assertIn(["modprobe", "snd-usb-audio"], commands)
            self.assertTrue(bus.exists())

    def test_only_legacy_package_needs_checkout_device_setup(self):
        for legacy in (True, False):
            progress = Progress(self.root / "status.json")
            progress.set("repairing_runtime", "Setup")

            def install(command, **kwargs):
                child = Progress(progress.path, resume=True)
                fields = {} if legacy else {"pi_devices_configured": True}
                child.set("runtime_installed", "Ready", **fields)

            with (
                self.subTest(legacy=legacy),
                patch.object(subprocess, "run", side_effect=install),
                patch.object(provision, "activate_devices") as activate,
                patch.object(provision, "setup_audio") as audio,
                patch.object(
                    provision.pwd,
                    "getpwnam",
                    create=True,
                    return_value=Mock(pw_dir="/home/pi"),
                ),
            ):
                provision.install_runtime("pi", progress)
            for action in (activate, audio):
                self.assertEqual(action.call_count, int(legacy))

    def test_missing_bus_reports_warning_without_opening_gauge(self):
        with (
            patch.object(Path, "exists", return_value=False),
            patch.object(subprocess, "run") as run,
        ):
            warning = provision.commission_battery("pi", Mock())
            run.assert_not_called()
        self.assertIn("Battery unchecked", warning)
        progress = Mock()
        with patch.object(provision, "run", return_value=Mock(stdout="")):
            provision.activate(progress, True, warning)
        self.assertIn(warning, progress.set.call_args.args[1])

    def test_unverified_gauge_warns_but_flash_failure_stops_setup(self):
        with (
            patch.object(Path, "exists", return_value=True),
            patch.object(
                subprocess,
                "run",
                side_effect=[
                    subprocess.CompletedProcess([], 21),
                    subprocess.CompletedProcess([], 20),
                    subprocess.CompletedProcess([], 1),
                ],
            ),
        ):
            self.assertIn("capacity", provision.commission_battery("pi", Mock()))
            self.assertIn("unverified", provision.commission_battery("pi", Mock()))
            with self.assertRaises(subprocess.CalledProcessError):
                provision.commission_battery("pi", Mock())

    def test_native_install_and_failed_replacement_preserve_existing_host(self):
        home = self.root / "home/pi"
        home.mkdir(parents=True)
        package = self.root / "payload"
        (package / "robot").mkdir(parents=True)
        (package / "systemd").mkdir()
        for name in (
            "robot/runtime.json",
            "robot/99-robot-hardware-ports.rules",
            "systemd/sourccey-host.service",
        ):
            (package / name).write_bytes((runtime_setup.HERE / name).read_bytes())
        runtime = json.loads((package / "robot/runtime.json").read_text())
        success = f"Native host {runtime['version']} protocol 3, OK"
        binary = package / "robot/sourccey-host"
        binary.write_bytes(b"initial")
        installed = self.root / "opt/sourccey-host/sourccey-host"
        progress = Progress(self.root / "progress.json")

        def path(value):
            if isinstance(value, str) and value.startswith(("/etc/", "/opt/")):
                return self.root / value.lstrip("/")
            return Path(value)

        with (
            patch.object(runtime_setup, "HERE", package),
            patch.object(runtime_setup, "Progress", return_value=progress),
            patch.object(runtime_setup, "Path", side_effect=path),
            patch.object(
                runtime_setup.pwd,
                "getpwnam",
                return_value=Mock(pw_dir=str(home), pw_uid=1000),
            ),
            patch.object(
                runtime_setup.runpy, "run_path", return_value={"install": Mock()}
            ),
            patch.object(
                subprocess,
                "run",
                return_value=Mock(stdout=success),
            ) as run,
            patch.object(runtime_setup, "setup_audio") as audio,
        ):
            runtime_setup.install("pi")
            self.assertEqual(installed.read_bytes(), b"initial")
            self.assertTrue(progress.data["pi_devices_configured"])
            audio.assert_called_once_with("pi", home)
            commands = [c.args[0] for c in run.call_args_list]
            self.assertFalse(any("pip" in cmd or "venv" in cmd for cmd in commands))
            self.assertIn(
                [
                    "runuser",
                    "-u",
                    "pi",
                    "--",
                    "/usr/bin/python3",
                    "-I",
                    str(package / "migrate_profile.py"),
                ],
                commands,
            )
            self.assertTrue(
                any(
                    cmd[:4] == ["runuser", "-u", "pi", "--"]
                    and cmd[-1] == "--self-test"
                    for cmd in commands
                )
            )
            self.assertEqual(
                (
                    self.root
                    / "etc/systemd/system/sourccey-host.service.d/account.conf"
                ).read_text(),
                "[Service]\nUser=pi\n",
            )
            binary.write_bytes(b"new")
            run.return_value.stdout = "Native host 9.9.9 protocol 3, OK"
            with self.assertRaises(ValueError):
                runtime_setup.activate_host("pi")
            self.assertEqual(installed.read_bytes(), b"initial")
            run.return_value.stdout = success
            runtime_setup.activate_host("pi")
            self.assertEqual(installed.read_bytes(), b"new")
            self.assertEqual(list(installed.parent.iterdir()), [installed])

    def test_host_rejects_privileged_or_invalid_account(self):
        with patch.object(runtime_setup.pwd, "getpwnam", return_value=Mock(pw_uid=0)):
            for account in ("root", "user\\nExtra", "-leading"):
                with self.assertRaises(ValueError):
                    runtime_setup.activate_host(account)
