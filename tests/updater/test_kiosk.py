import io
import json
import os
import shutil
import sys
import time
from pathlib import Path
from unittest.mock import Mock, patch

from fixtures import ROOT, ReleaseFixture, updater

sys.path[:0] = [str(ROOT / "setup"), str(ROOT / "deploy/robot")]
import hardware_setup
import manager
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

    def test_prompt_requires_saved_local_peer_and_idle_robot(self):
        with patch.object(station, "SETTINGS", self.root), patch.object(station, "CACHE", self.root):
            p = manager.PairPrompt()
            host = manager.Supervisor()
            peer = "192.168.5.10"
            self.assertIsNone(p.offer(peer))
            station.handle(dict(op="environment",name="local",api="http://192.168.5.10:8791",portal="http://localhost:3001"))
            self.assertIsNone(p.offer("192.168.5.11"))
            for _ in range(14):
                p.offer(peer)
            token = p.offer(peer)
            self.assertLessEqual(len(p.tokens), 12)
            self.assertTrue(token)
            p.request(peer, "invalid", host)
            self.assertIsNone(host.pair_prompt)
            p.request(peer, token, host)
            self.assertTrue(host.pair_prompt)
            self.assertNotIn(token, str(host.status()))
            self.assertFalse(p.tokens)
            host.mode="observe"
            self.assertFalse(host.can_prompt({"control":{"actions_enabled":True}}))
            self.assertFalse(host.can_prompt({"control":{"actions_enabled":False,"owner":"lan"}}))
            station.save(station.credentials(), {"version": 2})
            self.assertIsNone(p.offer(peer))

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

    def test_existing_user_uv_needs_no_download(self):
        binary = self.root / ".local/bin/uv"
        binary.parent.mkdir(parents=True)
        binary.write_text("#!/bin/sh\necho 'uv 0.9.1'\n")
        binary.chmod(0o755)
        with (
            patch.object(shutil, "which", return_value=None),
            patch.object(
                runtime_setup.urllib.request, "urlopen", side_effect=AssertionError
            ),
        ):
            self.assertEqual(runtime_setup.find_uv(self.root), binary)

    def test_invalid_uv_download_never_replaces_existing_binary(self):
        binary = self.root / "uv"
        binary.write_bytes(b"original")
        with patch.object(
            runtime_setup.urllib.request, "urlopen", return_value=io.BytesIO(b"corrupt")
        ):
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                runtime_setup.bootstrap_uv(binary)
        self.assertEqual(binary.read_bytes(), b"original")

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

    def test_runtime_identity_reports_installed_revision_without_source_credentials(
        self,
    ):
        package = Mock(version="0.2.11")
        package.read_text.return_value = json.dumps(
            {
                "url": "https://private-token@example.test/repo.git",
                "vcs_info": {"commit_id": "a" * 40},
            }
        )
        manager.runtime_identity.cache_clear()
        try:
            with patch.object(
                manager.importlib.metadata, "distribution", return_value=package
            ):
                identity = manager.runtime_identity()
                self.assertEqual(identity, {"version": "0.2.11", "commit": "a" * 40})
                self.assertNotIn("private-token", json.dumps(identity))
        finally:
            manager.runtime_identity.cache_clear()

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

    def test_real_child_exclusion_stale_status_and_stop(self):
        lock = self.root / "lock"
        lock.touch()
        host = manager.Supervisor()
        with (
            patch.object(manager, "LOCK", lock),
            patch.object(manager, "RUN", self.root),
            patch.dict(manager.JOBS, local=["-c", "import time;time.sleep(10)"]),
            patch.dict(os.environ, KIOSK_PYTHON=sys.executable),
        ):
            old = host.epoch
            host.handle({"op": "stop"})
            with self.assertRaises(ValueError):
                host.handle(dict(op="local", confirmed=True, epoch=old))
            with updater.motion_lock(lock), self.assertRaises(BlockingIOError):
                host.start("local")
            token = host.handle(dict(op="local", confirmed=True, epoch=host.epoch))[
                "session"
            ]
            try:
                with self.assertRaises(ValueError):
                    host.start("full")
                with self.assertRaises(updater.UpdateError), updater.motion_lock(lock):
                    pass
                sample = self.root / "sample"
                sample.write_text(
                    json.dumps(dict(pid=host.process.pid, at=time.monotonic() - 4))
                )
                self.assertFalse(host.status()["sample"])
                sample.write_text(
                    json.dumps(dict(pid=host.process.pid, at=time.monotonic()))
                )
                drive = dict(
                    op="drive",
                    session=token,
                    seq=1,
                    key="w",
                    time=time.time() * 1000,
                    press=1,
                    speed=0,
                )
                host.handle(drive)
                with self.assertRaises(ValueError):
                    host.handle(drive)
                with self.assertRaises(ValueError):
                    host.handle(dict(drive, seq=2, session="old"))
            finally:
                host.handle({"op": "stop"})
                host.process.wait(timeout=3)
                self.assertEqual(host.status()["mode"], "idle")
            with updater.motion_lock(lock):
                pass

    def test_observation_host_enables_and_disarms_actions_without_restarting(self):
        host = manager.Supervisor()
        host.process = Mock(pid=123, poll=Mock(return_value=None))
        host.mode = "observe"
        host.observation_host = True
        host.channel = Mock()
        host.session = "observation-session"
        with patch.object(manager, "RUN", self.root):
            sample = self.root / "sample"

            def report(enabled):
                sample.write_text(
                    json.dumps(
                        {
                            "pid": 123,
                            "at": time.monotonic(),
                            "control": {
                                "actions_enabled": enabled,
                                "request_id": host.control_request,
                            },
                        }
                    )
                )

            report(False)
            with patch.object(host, "start") as start:
                result = host.handle(
                    {"op": "remote", "confirmed": True, "epoch": host.epoch}
                )
                self.assertNotEqual(result["session"], "observation-session")
                start.assert_not_called()
            self.assertEqual(
                json.loads(host.channel.send.call_args.args[0]),
                {"actions": True, "request_id": host.control_request},
            )
            # Even a fresh sample cannot acknowledge an action request it has not processed.
            report(False)
            value = json.loads(sample.read_text())
            value["control"]["request_id"] = "old-request"
            sample.write_text(json.dumps(value))
            self.assertEqual(host.status()["mode"], "remote")
            self.assertGreater(host.transition, 0)
            report(True)
            self.assertEqual(host.status()["mode"], "remote")
            host.handle({"op": "disarm"})
            self.assertIsNone(host.session)
            self.assertEqual(
                json.loads(host.channel.send.call_args.args[0]),
                {"actions": False, "request_id": host.control_request},
            )
            report(False)
            self.assertEqual(host.status()["mode"], "observe")
            host.process.send_signal.assert_not_called()
            # Delayed confirmations cannot re-enable actions after the state changes.
            with self.assertRaises(ValueError):
                host.handle({"op": "remote", "confirmed": True, "epoch": "old"})

    def test_touchscreen_input_requires_ready_actions_fresh_token_and_ownership(self):
        host = manager.Supervisor()
        host.mode = "remote"
        host.session = "fresh"
        host.channel = Mock()
        state = {"sample": {"control": {"actions_enabled": True, "owner": None}}}
        request = dict(
            op="drive",
            session="fresh",
            seq=1,
            key="q",
            press=1,
            speed=0,
            time=time.time() * 1000,
            begin=True,
        )
        with patch.object(host, "status", return_value=state):
            host.handle(request)
            self.assertEqual(json.loads(host.channel.send.call_args.args[0])[0], "q")
            for owner in ("lan", "cloud"):
                state["sample"]["control"]["owner"] = owner
                with self.assertRaisesRegex(ValueError, "Workstation owns"):
                    host.handle(dict(request, seq=2))
            state["sample"]["control"]["owner"] = "kiosk"
            host.handle(dict(request, seq=2, key=""))
            with self.assertRaises(ValueError):
                host.handle(dict(request, seq=3, session="old"))
            state["sample"]["control"]["actions_enabled"] = False
            with self.assertRaisesRegex(ValueError, "not enabled"):
                host.handle(dict(request, seq=3))
            state["sample"]["control"]["actions_enabled"] = True
            host.transition = time.monotonic()
            with self.assertRaises(ValueError):
                host.handle(dict(request, seq=3))
        self.assertEqual(host.channel.send.call_count, 2)

    def test_automatic_start_only_starts_observations_and_stop_suspends_it(self):
        host = manager.Supervisor()
        host.auto_observe = True
        host.next_observe = 0
        with patch.object(host, "start") as start:
            host.tick()
            start.assert_called_once_with("observe")
            host.handle({"op": "stop"})
            host.next_observe = 0
            host.tick()
            start.assert_called_once()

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
