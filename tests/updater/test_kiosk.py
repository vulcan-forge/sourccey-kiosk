import json
import os
import shutil
import sys
from pathlib import Path
from unittest.mock import Mock, patch

from fixtures import ROOT, ReleaseFixture, updater

sys.path[:0] = [str(ROOT / "setup"), str(ROOT / "deploy/robot")]
import hardware_setup
import provision
import runtime_setup
import station

import setup


class Kiosk(ReleaseFixture):
    def setUp(self):
        super().setUp()
        (self.root / "session").mkdir()
        self.progress_env = patch.dict(
            os.environ, {"XDG_RUNTIME_DIR": str(self.root / "session")}
        )
        self.progress_env.start()
        self.addCleanup(self.progress_env.stop)

    def test_pairing_peer_requires_saved_local_origin_and_unpaired_robot(self):
        with (
            patch.object(station, "SETTINGS", self.root),
            patch.object(station, "CACHE", self.root),
        ):
            peer = "192.168.5.10"
            self.assertFalse(station.pairing_peer(peer))
            station.handle(
                dict(
                    op="environment",
                    name="local",
                    api="http://192.168.5.10:8791",
                    portal="http://localhost:3001",
                )
            )
            self.assertTrue(station.pairing_peer(peer))
            self.assertFalse(station.pairing_peer("192.168.5.11"))
            station.save(station.credentials(), {"version": 2})
            self.assertFalse(station.pairing_peer(peer))

    def test_runtime_installer_imports_with_isolated_python(self):
        import subprocess

        result = subprocess.run(
            [
                sys.executable,
                "-I",
                "-c",
                "import runpy; runpy.run_path("
                + repr(str(ROOT / "deploy/runtime_setup.py"))
                + ", run_name='installer_import_test')",
            ],
            cwd=self.root,
            text=True,
            capture_output=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_hardware_boot_config_is_global_idempotent_and_preserves_other_options(
        self,
    ):
        original = "[all]\nusb_max_current_enable=0\ndtoverlay=custom\n[none]\n# disabled section\n"
        configured = hardware_setup.boot_config(original)
        self.assertIn(original.rstrip(), configured)
        self.assertIn("[all]\ndtparam=i2c_arm=on\ndtparam=spi=on\n[pi5]", configured)
        self.assertIn("usb_max_current_enable=1", configured)
        self.assertIn("dtparam=fan_temp3_speed=255", configured)
        self.assertEqual(hardware_setup.boot_config(configured), configured)
        path = self.root / "config.txt"
        path.write_text(original)
        self.assertTrue(hardware_setup.configure_boot(path))
        self.assertFalse(hardware_setup.configure_boot(path))
        self.assertEqual(
            path.with_name("config.txt.before-sourccey-hardware").read_text(), original
        )

    def test_malformed_boot_block_is_rejected(self):
        with self.assertRaises(ValueError):
            hardware_setup.boot_config(hardware_setup.BEGIN)

    def test_capture_presence_is_not_inferred_from_playback(self):
        original = Path.read_text
        for pcm, expected in [
            ("00-00: USB : playback 1", False),
            ("00-00: USB : playback 1 : capture 1", True),
        ]:

            def read(path, *args, **kwargs):
                if str(path) == "/proc/asound/pcm":
                    return pcm
                return original(path, *args, **kwargs)

            with patch.object(Path, "read_text", read):
                self.assertEqual(
                    station.system_info()["devices"]["microphone"], expected
                )

    def test_reject_legacy_runtime_before_staging_a_host(self):
        (self.root / "robot").mkdir()
        metadata = self.root / "robot/runtime.json"
        with (
            patch.object(runtime_setup, "HERE", self.root),
            patch.object(runtime_setup, "account_home", return_value=self.root),
            patch.object(runtime_setup.shutil, "copyfile") as copy,
            patch.object(runtime_setup.subprocess, "run") as run,
        ):
            for spec in [
                {"lerobot-vulcan": "legacy"},
                {"implementation": "native", "protocol_version": 2, "version": "0.1.0"},
                {
                    "implementation": "native",
                    "protocol_version": 3,
                    "version": "unknown",
                },
            ]:
                metadata.write_text(json.dumps(spec))
                with self.assertRaisesRegex(ValueError, "Unsupported native runtime"):
                    runtime_setup.activate_host("pi")
            copy.assert_not_called()
            run.assert_not_called()

    def test_exact_tag_and_wrong_signed_version(self):
        source = self.root / "release"
        self.bundle(source)

        def download(url, path, limit):
            shutil.copyfile(source / url.split("/")[-1], path)

        dest = self.root / "download"
        dest.mkdir()
        setup.fetch(dest, self.key, "v0.1.1", download)
        with self.assertRaisesRegex(ValueError, "differs"):
            setup.fetch(dest, self.key, "v0.1.2", download)
        with self.assertRaises(updater.UpdateError):
            setup.fetch(dest, self.key, "v../latest", download)

    def test_preflight_is_read_only_and_conflicts_block_build_before_changes(self):
        device = updater.Updater()
        with (
            patch.object(updater, "Updater", return_value=device),
            patch.object(device, "platform_check"),
            patch.object(device, "ensure_host_stopped") as stopped,
            patch.object(setup, "build") as build,
            patch.object(setup.subprocess, "run") as commands,
            patch.object(sys, "argv", ["setup.py", "--preflight"]),
        ):
            setup.main()
            stopped.assert_called_once()
            build.assert_not_called()
            commands.assert_not_called()
            stopped.side_effect = updater.UpdateError("Stop old desktop")
            with patch.object(sys, "argv", ["setup.py", "--build"]):
                with self.assertRaisesRegex(updater.UpdateError, "old desktop"):
                    setup.main()
            build.assert_not_called()
            commands.assert_not_called()

    def test_pair_claim_preserves_identity_and_hides_secret(self):
        with (
            patch.object(station, "CACHE", self.root),
            patch.object(station, "SETTINGS", self.root),
            patch.object(
                station,
                "request",
                return_value={
                    "protocol": "vulcan-robot/v1",
                    "bridgeId": "bridge",
                    "robotId": "bridge:sourccey",
                    "token": "private-value",
                },
            ) as http,
        ):
            result = station.pairing(True, "a" * 32)
            self.assertEqual(result["status"], "claimed")
            self.assertNotIn("private-value", json.dumps(result))
            identity = station.device_id()
            path = station.credentials()
            saved = json.loads(path.read_text())
            self.assertEqual(saved["device_id"], identity)
            self.assertEqual(saved["device_auth_token"], "private-value")
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(station.pairing(False), result)
            self.assertEqual(http.call_count, 1)
            self.assertEqual(http.call_args.args[1]["kind"], "robot")
            self.assertTrue(http.call_args.args[0].startswith("https://app."))
            self.assertNotIn("api.", http.call_args.args[0])

    def test_new_pairing_does_not_overwrite_legacy_studio_credentials(self):
        with (
            patch.object(station, "CACHE", self.root),
            patch.object(station, "SETTINGS", self.root),
        ):
            legacy = station.credentials().with_name("cloud_device_credentials.json")
            legacy.parent.mkdir(parents=True)
            legacy.write_text("legacy-backup")
            self.assertIsNone(station.pairing(False)["status"])
            self.assertEqual(legacy.read_text(), "legacy-backup")
            with self.assertRaises(ValueError):
                station.pairing(True, "not-a-pairing-code")

    def test_lightdm_preserves_other_seats(self):
        text = (
            "[Seat:*]\nuser-session=old\nfoo=keep\n[Seat:seat1]\nuser-session=other\n"
        )
        changed = provision.session_override(text)
        self.assertNotIn("\nuser-session=old", changed)
        self.assertIn("foo=keep", changed)
        self.assertIn("\nuser-session=other", changed)
        self.assertEqual(provision.session_override(changed), changed)

    def test_wifi_escaped_names(self):
        self.assertEqual(
            station.rows(r"Lab\:West:74:WPA2"), [["Lab:West", "74", "WPA2"]]
        )

    def test_setup_fetches_from_a_versioned_https_folder(self):
        source = self.root / "release"
        self.bundle(source)
        dest = self.root / "download"
        dest.mkdir()
        urls = []

        def download(url, path, limit):
            urls.append(url)
            shutil.copyfile(source / path.name, path)

        setup.fetch(
            dest, self.key, "v0.1.1", download, base="https://robot.example/releases"
        )
        self.assertTrue(
            all(
                url.startswith("https://robot.example/releases/v0.1.1/") for url in urls
            )
        )
        for base in [
            "http://robot.example",
            "https://user:secret@robot.example",
            "https://robot.example/a/../b",
            "https://robot.example/?token=secret",
        ]:
            with self.assertRaises(updater.UpdateError):
                updater.release_base(base)

    def test_setup_runs_from_an_unrelated_working_directory(self):
        import subprocess

        result = subprocess.run(
            [sys.executable, ROOT / "setup/setup.py", "--help"],
            cwd=self.root,
            text=True,
            capture_output=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--previous", result.stdout)
        self.assertIn("--release-base-url", result.stdout)

    def test_plain_setup_uses_signed_release_even_between_tags(self):
        device = self.device()
        for outputs in (["v0.1.1"], ["", "v0.1.1"]):
            with (
                self.subTest(outputs=outputs),
                patch.object(
                    sys, "argv", ["setup/setup.py", "--public-key", str(self.key)]
                ),
                patch.object(setup.updater, "Updater", return_value=device),
                patch.object(device, "platform_check"),
                patch.object(setup.subprocess, "check_output", side_effect=outputs),
                patch.object(setup, "build") as build,
                patch.object(setup, "fetch") as fetch,
                patch.object(setup.subprocess, "run") as run,
            ):
                setup.main()
            build.assert_not_called()
            self.assertEqual(fetch.call_args.args[2], "v0.1.1")
            command = run.call_args.args[0]
            self.assertIn("--runtime", command)
            self.assertNotIn("--development", command)
            self.assertIn(ROOT / "deploy/provision.py", command)

    def test_ambiguous_or_missing_release_requires_a_selector(self):
        for outputs in (
            ["v1.0.0\nv1.0.1"],
            ["", setup.subprocess.CalledProcessError(128, "git")],
        ):
            with (
                patch.object(setup.subprocess, "check_output", side_effect=outputs),
                self.assertRaisesRegex(ValueError, "--tag"),
            ):
                setup.checkout_tag()

    def test_build_and_tag_setup_provision_runtime_unless_ui_only(self):
        device = self.device()
        for source in (["--build"], ["--tag", "v0.1.1"]):
            for ui_only in (False, True):
                with self.subTest(source=source, ui_only=ui_only):
                    argv = ["setup/setup.py", *source, "--public-key", str(self.key)]
                    if ui_only:
                        argv.append("--ui-only")
                    with (
                        patch.object(sys, "argv", argv),
                        patch.object(setup.updater, "Updater", return_value=device),
                        patch.object(device, "platform_check"),
                        patch.object(setup, "build", return_value=self.key) as build,
                        patch.object(setup, "fetch") as fetch,
                        patch.object(setup.subprocess, "run") as run,
                    ):
                        setup.main()
                    command = run.call_args.args[0]
                    self.assertIn(ROOT / "deploy/provision.py", command)
                    self.assertEqual("--runtime" in command, not ui_only)
                    self.assertEqual(build.called, "--build" in source)
                    self.assertEqual(fetch.called, "--tag" in source)

    def test_provisioning_holds_first_install_lock_until_gauge_verification(self):
        device = self.device()
        bundle = self.root / "bundle"
        self.bundle(bundle)
        lock = self.root / "first-install.lock"
        argv = [
            "provision.py",
            str(bundle),
            "--public-key",
            str(self.key),
            "--kiosk-user",
            "pi",
        ]
        events = []

        def battery(user, progress):
            with self.assertRaises(updater.UpdateError), updater.motion_lock(lock):
                self.fail("Gauge commissioning must have exclusive hardware access")
            events.append("battery")
            if fail:
                raise ValueError("Verification failed")
            return ""

        def activate(progress, runtime, warning):
            with updater.motion_lock(lock):
                events.append("host" if runtime else "display")

        for flags, fail, expected in (
            (["--runtime"], False, ["battery", "host"]),
            (["--runtime", "--skip-battery"], False, ["host"]),
            ([], False, ["display"]),
            (["--runtime"], True, ["battery"]),
        ):
            events.clear()
            with (
                self.subTest(flags=flags, fail=fail),
                patch.object(sys, "argv", [*argv, *flags]),
                patch.object(os, "geteuid", return_value=0),
                patch.object(os, "umask"),
                patch.object(provision.pwd, "getpwnam", return_value=Mock(pw_uid=1000)),
                patch.object(provision, "MOTION_LOCK", lock),
                patch.object(provision, "Updater", return_value=device),
                patch.object(provision, "install") as install,
                patch.object(provision, "commission_battery", side_effect=battery),
                patch.object(provision, "activate", side_effect=activate),
            ):
                if fail:
                    with self.assertRaisesRegex(ValueError, "Verification failed"):
                        provision.main()
                else:
                    provision.main()
                install.assert_called_once()
                self.assertEqual(events, expected)

    def test_offline_restore_does_not_accept_a_network_tag(self):
        with (
            patch.object(
                sys,
                "argv",
                ["setup/setup.py", "--previous", "--offline", "--tag", "v0.1.0"],
            ),
            patch.object(setup.subprocess, "run") as run,
        ):
            with self.assertRaises(SystemExit):
                setup.main()
        run.assert_not_called()
