"""First-install and repeat provisioning without access to live hardware."""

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
                patch.object(
                    provision, "installed_python", return_value="/env/bin/python"
                ),
                patch.object(provision, "ensure_imu") as imu,
                patch.object(provision, "setup_audio") as audio,
                patch.object(
                    provision.pwd,
                    "getpwnam",
                    create=True,
                    return_value=Mock(pw_dir="/home/pi"),
                ),
            ):
                provision.install_runtime("pi", progress)
            for action in (activate, imu, audio):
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
            patch.object(provision, "installed_python", return_value="/env/bin/python"),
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

    @unittest.skipUnless(sys.platform == "linux", "Pi filesystem layout")
    def test_runtime_first_install_cache_hit_and_missing_interpreter(self):
        home = self.root / "home/pi"
        progress = Progress(self.root / "progress.json")

        def path(value):
            if str(value).startswith(("/etc/", "/opt/")):
                return self.root / str(value).lstrip("/")
            return Path(value)

        def command(args, **kwargs):
            if "venv" in args:
                python = args[-1] / "bin/python"
                python.parent.mkdir(exist_ok=True, parents=True)
                python.touch()
            if "touch" in args:
                args[-1].touch()
            return Mock(stdout="/tools/uv", returncode=0)

        with (
            patch.object(runtime_setup, "Progress", return_value=progress),
            patch.object(runtime_setup, "Path", side_effect=path),
            patch.object(
                runtime_setup.pwd, "getpwnam", return_value=Mock(pw_dir=str(home))
            ),
            patch.object(
                runtime_setup.runpy, "run_path", return_value={"install": Mock()}
            ),
            patch.object(subprocess, "run", side_effect=command) as run,
            patch.object(runtime_setup, "setup_audio") as audio,
            patch.object(runtime_setup, "ensure_imu") as imu,
        ):
            for phase in ("fresh", "cached", "broken"):
                if phase == "broken":
                    imu.call_args.args[1].unlink()
                run.reset_mock()
                runtime_setup.install("pi")
                commands = [c.args[0] for c in run.call_args_list]
                installs = [
                    cmd for cmd in commands if "pip" in cmd and "install" in cmd
                ]
                self.assertEqual(len(installs), int(phase != "cached"))
                for install in installs:
                    self.assertIn("gpiod", install)
                    self.assertIn("cpu", install)
                self.assertTrue(progress.data["pi_devices_configured"])
            self.assertEqual(audio.call_count, 3)
            self.assertEqual(imu.call_count, 3)
