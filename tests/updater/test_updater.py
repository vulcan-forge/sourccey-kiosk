import fcntl
import json
import shutil
import stat
import subprocess
import types
import urllib.error
from pathlib import Path
from unittest.mock import Mock, call, patch

from fixtures import ReleaseFixture, updater


class VerificationTests(ReleaseFixture):
    def test_real_signature_and_debian_metadata_are_verified(self):
        folder = self.root / "release"
        manifest = self.bundle(folder)
        self.assertEqual(updater.read_manifest(folder, self.key), manifest)
        self.assertEqual(
            updater.verify_package(folder, manifest).name, manifest["package"]["file"]
        )

    def test_tampered_manifest_is_rejected_before_metadata_is_used(self):
        folder = self.root / "release"
        self.bundle(folder)
        (folder / "update.json").write_text('{"version":"9.9.9"}')
        with self.assertRaisesRegex(updater.UpdateError, "signature"):
            updater.read_manifest(folder, self.key)

    def test_tampered_package_is_rejected_before_dpkg_reads_it(self):
        folder = self.root / "release"
        manifest = self.bundle(folder)
        package = folder / manifest["package"]["file"]
        data = bytearray(package.read_bytes())
        data[-1] ^= 1
        package.write_bytes(data)
        runner = Mock()
        with self.assertRaisesRegex(updater.UpdateError, "checksum"):
            updater.verify_package(folder, manifest, runner)
        runner.assert_not_called()

    def test_other_platform_and_signed_cross_repository_url_are_rejected(self):
        folder = self.root / "release"
        manifest = self.bundle(folder)
        manifest["package"]["url"] = "https://github.com/another/repo/package.deb"
        (folder / "update.json").write_text(json.dumps(manifest))
        self.sign(folder)
        with self.assertRaisesRegex(updater.UpdateError, "location"):
            updater.read_manifest(folder, self.key)

    def test_wrong_architecture_and_package_name_are_rejected(self):
        for field in ({"architecture": "amd64"}, {"package_name": "other-package"}):
            with self.subTest(field=field):
                folder = self.root / str(len(list(self.root.iterdir())))
                manifest = self.bundle(folder, **field)
                with self.assertRaisesRegex(updater.UpdateError, "Debian package"):
                    updater.verify_package(folder, manifest)

    def test_prerelease_is_only_accepted_when_explicit(self):
        folder = self.root / "release"
        self.bundle(folder, "0.2.0-rc.1")
        with self.assertRaises(updater.UpdateError):
            updater.read_manifest(folder, self.key)
        self.assertEqual(
            updater.read_manifest(folder, self.key, stable=False)["version"],
            "0.2.0-rc.1",
        )

    def test_package_symlink_is_rejected(self):
        folder = self.root / "release"
        manifest = self.bundle(folder)
        package = folder / manifest["package"]["file"]
        copied = self.root / "copy.deb"
        package.rename(copied)
        package.symlink_to(copied)
        with self.assertRaises(updater.UpdateError):
            updater.verify_package(folder, manifest)


class DeviceTests(ReleaseFixture):
    def feed(self, device, folder):
        calls = []

        def downloader(url, destination, limit):
            calls.append(url)
            name = url.rsplit("/", 1)[-1]
            source = folder / {
                "latest.json": "update.json",
                "latest.sig": "update.sig",
            }.get(name, name)
            if source.stat().st_size > limit:
                raise updater.UpdateError("oversized")
            shutil.copyfile(source, destination)

        device.downloader = downloader
        return calls

    def status(self, device):
        return json.loads((device.public / "status.json").read_text())

    def test_check_stages_a_verified_update_without_installing_it(self):
        device = self.device()
        folder = self.root / "release"
        self.bundle(folder)
        self.feed(device, folder)
        device.check()
        self.assertEqual(self.status(device)["state"], "ready")
        self.assertTrue((device.state / "ready/update.sig").exists())
        self.assertFalse(any(args[0] == "apt-get" for args in self.commands))

    def test_cached_release_does_not_download_package_again(self):
        device = self.device()
        folder = self.root / "release"
        self.bundle(folder)
        calls = self.feed(device, folder)
        device.check()
        device.check()
        self.assertEqual(len([url for url in calls if url.endswith(".deb")]), 1)

    def test_background_poll_reuses_only_a_valid_signature_for_identical_bytes(self):
        device = self.device()
        folder = self.root / "release"
        self.bundle(folder)
        calls = self.feed(device, folder)
        device.check()
        calls.clear()
        with patch.object(device, "status", wraps=device.status) as status:
            self.assertEqual(device.check(background=True), "0.1.1")
            self.assertEqual(status.call_count, 1)
            self.assertEqual(status.call_args.args[0], "ready")
        self.assertEqual([url.split("/")[-1] for url in calls], ["latest.json"])
        cache = device.state / "stable-signature.json"
        entry = json.loads(cache.read_text())
        entry["signature"] = "ab" * 64
        cache.write_text(json.dumps(entry))
        calls.clear()
        self.assertEqual(device.check(), "0.1.1")
        self.assertEqual([url.split("/")[-1] for url in calls], ["latest.json", "update.sig"])
        (folder / "update.json").write_bytes((folder / "update.json").read_bytes() + b" ")
        with self.assertRaisesRegex(updater.UpdateError, "signature"):
            device.check()
        self.assertTrue((device.state / "ready/update.json").exists())

    def test_failed_stage_rename_restores_last_verified_download(self):
        device = self.device()
        folder = self.root / "release"
        self.bundle(folder)
        self.feed(device, folder)
        device.check()
        self.bundle(folder, "0.1.2")
        rename = Path.rename

        def fail_download(path, destination):
            if path.name.startswith("download-"):
                raise OSError("stage failed")
            return rename(path, destination)

        with patch.object(Path, "rename", fail_download), self.assertRaises(OSError):
            device.check()
        ready = device.state / "ready"
        manifest = updater.read_manifest(ready, device.key)
        self.assertEqual(manifest["version"], "0.1.1")
        updater.verify_package(ready, manifest)

    def test_old_release_cannot_downgrade_or_even_download_a_package(self):
        device = self.device()
        self.version = "0.3.0"
        folder = self.root / "release"
        self.bundle(folder)
        calls = self.feed(device, folder)
        device.check()
        self.assertEqual(self.status(device)["state"], "up_to_date")
        self.assertEqual(self.status(device)["stable_check"]["version"], "0.1.1")
        self.assertFalse(any(url.endswith(".deb") for url in calls))

    def test_download_failure_preserves_previous_verified_stage(self):
        device = self.device()
        self.bundle(device.state / "ready")
        folder = self.root / "release"
        self.bundle(folder, "0.1.2")
        self.feed(device, folder)
        original = device.downloader
        device.downloader = lambda url, path, limit: (
            (_ for _ in ()).throw(OSError("offline"))
            if url.endswith(".deb")
            else original(url, path, limit)
        )
        with self.assertRaises(OSError):
            device.check()
        self.assertEqual(
            updater.read_manifest(device.state / "ready", self.key)["version"], "0.1.1"
        )

    def test_no_releases_is_an_explicit_nonfatal_state(self):
        device = self.device()
        device.downloader = Mock(
            side_effect=urllib.error.HTTPError(
                "https://github.com", 404, "missing", {}, None
            )
        )
        device.check()
        self.assertEqual(self.status(device)["state"], "unavailable")

        self.assertIsNone(self.status(device)["stable_check"]["version"])

    def test_denied_stable_manifest_needs_explicit_empty_channel(self):
        device = self.device()
        layout = dict(
            schema=1,
            repository=updater.REPOSITORY,
            base_url=updater.DEFAULT_RELEASE_BASE,
            stable_initialized=False,
        )

        def fetch(url, path, limit):
            if url == updater.DEFAULT_RELEASE_BASE + "layout.json":
                path.write_text(json.dumps(layout))
                return
            raise urllib.error.HTTPError(url, 403, "denied", {}, None)

        device.downloader = fetch
        device.check()
        self.assertEqual(self.status(device)["state"], "unavailable")
        with self.assertRaises(urllib.error.HTTPError):
            device.check(tag="v0.1.0")
        with self.assertRaises(urllib.error.HTTPError):
            device.check(base="https://example.com/custom/")
        for value in (True, None, "false"):
            layout["stable_initialized"] = value
            with self.assertRaisesRegex(updater.UpdateError, "403"):
                device.check()

    def test_active_robot_host_blocks_maintenance(self):
        device = self.device()
        (device.proc / "42").mkdir()
        (device.proc / "42/cmdline").write_bytes(
            b"python3\0/opt/runtime/bin/sourccey-host\0"
        )
        with self.assertRaisesRegex(updater.UpdateError, "Stop the robot host"):
            device.maintenance()
        self.assertFalse((device.public / "maintenance.json").exists())

    def test_old_desktop_manual_drive_and_worker_block_migration(self):
        device = self.device()
        for argument in (
            b"/usr/bin/vulcan-studio",
            b"lerobot_robot_sourccey.robots.sourccey.manual_drive",
            b"lerobot_robot_sourccey.robots.sourccey.modules.websocket_relay.main",
            b"/opt/sourccey-host/worker.py",
        ):
            with self.subTest(argument=argument):
                process = device.proc / "43"
                process.mkdir(exist_ok=True)
                (process / "cmdline").write_bytes(
                    b"python3\0" + argument + b"\0secret-token\0"
                )
                with self.assertRaises(updater.UpdateError) as raised:
                    device.ensure_host_stopped()
                self.assertNotIn("secret-token", str(raised.exception))
                self.assertIn("PID 43", str(raised.exception))

    def test_no_maintenance_authorization_blocks_install_before_apt(self):
        device = self.device()
        with self.assertRaises(FileNotFoundError):
            device.apply()
        self.assertFalse(any(args[0] == "apt-get" for args in self.commands))

    def test_unprivileged_or_expired_maintenance_file_is_rejected(self):
        device = self.device()
        device.public.mkdir()
        permit = device.public / "maintenance.json"
        permit.write_text('{"expires_at":0}')
        fake = types.SimpleNamespace(st_mode=stat.S_IFREG | 0o644, st_uid=0)
        with patch.object(Path, "lstat", return_value=fake):
            with self.assertRaisesRegex(updater.UpdateError, "expired"):
                device.require_maintenance()
        fake.st_uid = 1000
        with patch.object(Path, "lstat", return_value=fake):
            with self.assertRaisesRegex(updater.UpdateError, "Invalid maintenance"):
                device.require_maintenance()

    def prepare_apply(self):
        device = self.device()
        self.bundle(device.state / "installed", "0.1.0")
        self.bundle(device.state / "ready", "0.1.1")
        device.require_maintenance = Mock()
        device.session = Mock(return_value=subprocess.CompletedProcess([], 0, "", ""))
        device.restart_and_wait = Mock()
        return device

    def touchscreen(self):
        device = self.prepare_apply()
        device.config.with_name("runtime.json").write_text("{}")
        self.request = self.enterContext(patch("update_host.request"))
        self.idle = {"protocol": 1, "mode": "idle", "epoch": "idle", "stopping": False}
        self.live = {
            **self.idle,
            "mode": "observe",
            "epoch": "first",
            "sample": {
                "pid": 1234,
                "control": {"actions_enabled": False, "owner": None},
                "imu": True,
                "cameras": {
                    name: True
                    for name in (
                        "front_left",
                        "front_right",
                        "front_bottom",
                        "wrist_left",
                        "wrist_right",
                    )
                },
                "motors": {
                    side + "_" + joint: {"connected": True, "age_s": 1}
                    for side in ("left", "right")
                    for joint in (
                        "shoulder_pan",
                        "shoulder_lift",
                        "elbow_flex",
                        "wrist_flex",
                        "wrist_roll",
                        "gripper",
                    )
                },
            },
        }
        self.request.side_effect = [self.live, {}, self.idle, self.idle, {}, self.live]
        return device

    def test_touchscreen_resumes_observations_outside_lock_without_a_permit(self):
        device = self.touchscreen()

        def command(op, **fields):
            if op == "observe":
                with updater.motion_lock():
                    self.assertEqual(self.version, "0.1.1")
            return next(states)

        states = iter([self.live, {}, self.idle, self.idle, {}, self.live])
        self.request.side_effect = command

        def verify_locked(version):
            with self.assertRaises(updater.UpdateError), updater.motion_lock():
                pass

        device.restart_and_wait.side_effect = verify_locked
        device.apply(touchscreen=True)
        device.require_maintenance.assert_not_called()
        self.assertFalse((device.public / "maintenance.json").exists())
        self.assertEqual(
            self.request.call_args_list,
            [
                call("status"),
                call("stop", epoch="first"),
                call("status"),
                call("status"),
                call("observe", confirmed=True, epoch="idle"),
                call("status"),
            ],
        )
        self.assertEqual(self.status(device)["state"], "installed")
        self.assertIn("Observations restored", self.status(device)["message"])

    def test_touchscreen_preserves_idle_and_does_not_start_cameras(self):
        device = self.touchscreen()
        self.request.side_effect = [self.idle]
        device.apply(touchscreen=True)
        self.request.assert_called_once_with("status")
        self.assertIn("remain off", self.status(device)["message"])

    def test_touchscreen_does_not_interrupt_control_stale_samples_or_maintenance(self):
        device = self.touchscreen()
        for state in [
            *(
                {**self.live, "mode": mode}
                for mode in (
                    "local",
                    "remote",
                    "disarming",
                    "qa",
                    "full",
                    "calibrate",
                    "untorque",
                )
            ),
            {**self.live, "stopping": True},
            {**self.live, "sample": {}},
            {**self.idle, "maintenance": {"result": "running"}},
            {**self.live, "sample": {"pid": 1, "control": {"actions_enabled": True}}},
            {
                **self.live,
                "sample": {
                    "pid": 1,
                    "control": {"actions_enabled": False, "owner": "desktop"},
                },
            },
            OSError("Host unavailable"),
        ]:
            with self.subTest(state=state):
                self.request.reset_mock()
                self.request.side_effect = [state]
                device.apply(touchscreen=True)
                self.request.assert_called_once_with("status")
                self.assertEqual(self.status(device)["state"], "ready")
                self.assertEqual(self.version, "0.1.0")

    def test_touchscreen_rejects_rc_downgrade_or_tampering_before_pause(self):
        device = self.touchscreen()
        for version in ("0.2.0-rc.1", "0.0.9", "0.1.0"):
            self.bundle(device.state / "ready", version)
            with self.assertRaises(updater.UpdateError):
                device.apply(touchscreen=True)
        self.bundle(device.state / "ready", "0.1.1")
        (device.state / "installed/update.sig").write_bytes(b"x" * 64)
        with self.assertRaises(updater.UpdateError):
            device.apply(touchscreen=True)
        for option in ("reinstall", "rollback", "allow_older"):
            with self.assertRaises(updater.UpdateError):
                device.apply(touchscreen=True, **{option: True})
        self.request.assert_not_called()
        self.assertFalse(any(args[0] == "apt-get" for args in self.commands))

    def test_touchscreen_reports_missing_hardware_without_rolling_back(self):
        device = self.touchscreen()
        sample = self.live["sample"]
        sample["cameras"]["wrist_left"] = False
        sample["imu"] = False
        sample["motors"]["right_gripper"]["age_s"] = 10
        with patch("update_host.time") as clock:
            clock.monotonic.side_effect = [0, 1, 2, 3, 50]
            device.apply(touchscreen=True)
        self.assertEqual(self.version, "0.1.1")
        report = self.status(device)
        self.assertEqual(report["state"], "installed")
        self.assertEqual(
            report["hardware_warning"],
            "No fresh reading from IMU, right gripper, left wrist camera.",
        )

    def test_touchscreen_restores_observations_after_successful_rollback(self):
        device = self.touchscreen()
        device.restart_and_wait.side_effect = [updater.UpdateError("page failed"), None]
        with self.assertRaises(updater.RolledBackError):
            device.apply(touchscreen=True)
        self.assertEqual(self.version, "0.1.0")
        self.assertIn(
            call("observe", epoch="idle", confirmed=True), self.request.call_args_list
        )
        self.assertEqual(self.status(device)["state"], "rolled_back")

    def test_touchscreen_does_not_resume_after_failed_rollback(self):
        device = self.touchscreen()
        device.restart_and_wait.side_effect = updater.UpdateError("page failed")
        with self.assertRaisesRegex(updater.UpdateError, "administrator recovery"):
            device.apply(touchscreen=True)
        self.assertTrue((device.state / "transaction.json").exists())
        self.assertEqual(self.request.call_count, 3)

    def test_touchscreen_respects_changed_epoch_before_resume(self):
        device = self.touchscreen()
        self.request.side_effect = [
            self.live,
            {},
            self.idle,
            {**self.idle, "epoch": "changed"},
        ]
        device.apply(touchscreen=True)
        self.assertIn("state changed", self.status(device)["hardware_warning"])
        self.assertEqual(self.request.call_count, 4)

    def test_touchscreen_leaves_observations_alone_with_a_legacy_controller(self):
        device = self.touchscreen()
        (device.proc / "43").mkdir()
        (device.proc / "43/cmdline").write_bytes(b"python3\0sourccey-manual-drive\0")
        device.apply(touchscreen=True)
        self.request.assert_called_once_with("status")
        self.assertEqual(self.status(device)["state"], "ready")
        self.assertEqual(self.version, "0.1.0")

    def test_touchscreen_waits_for_startup_and_live_readings(self):
        device = self.touchscreen()
        self.request.side_effect = [
            self.live,
            {},
            {**self.live, "stopping": True},
            self.idle,
            self.idle,
            {},
            {**self.live, "sample": {}},
            self.live,
        ]
        with patch("update_host.time") as clock:
            clock.monotonic.return_value = 0
            device.apply(touchscreen=True)
        self.assertEqual(clock.sleep.call_args_list, [call(0.2), call(1)])
        self.assertIn("Observations restored", self.status(device)["message"])

    def test_touchscreen_blocks_legacy_controller(self):
        device = self.touchscreen()
        self.request.side_effect = [self.idle]
        (device.proc / "43").mkdir()
        (device.proc / "43/cmdline").write_bytes(b"python3\0sourccey-manual-drive\0")
        with self.assertRaisesRegex(updater.UpdateError, "Stop the robot host"):
            device.apply(touchscreen=True)
        self.assertEqual(self.version, "0.1.0")

    def test_install_reverifies_and_keeps_a_signed_rollback_copy(self):
        device = self.prepare_apply()
        device.apply()
        self.assertEqual(self.version, "0.1.1")
        self.assertEqual(self.status(device)["state"], "installed")
        self.assertEqual(
            updater.read_manifest(device.state / "previous", self.key)["version"],
            "0.1.0",
        )
        self.assertFalse((device.state / "transaction.json").exists())
        self.assertFalse((device.state / "ready").exists())

    def test_tampering_between_download_and_apply_prevents_install(self):
        device = self.prepare_apply()
        (device.state / "ready/update.sig").write_bytes(b"x" * 64)
        with self.assertRaisesRegex(updater.UpdateError, "signature"):
            device.apply()
        self.assertFalse(any(args[0] == "apt-get" for args in self.commands))

    def test_failed_page_health_restores_the_previous_package(self):
        device = self.prepare_apply()
        device.restart_and_wait.side_effect = [updater.UpdateError("failed page"), None]
        with self.assertRaisesRegex(updater.UpdateError, "rolled back"):
            device.apply()
        self.assertEqual(self.version, "0.1.0")
        self.assertEqual(self.status(device)["state"], "rolled_back")
        self.assertFalse((device.state / "transaction.json").exists())

    def test_explicit_rollback_restores_previous_version(self):
        device = self.prepare_apply()
        device.apply()
        device.apply(rollback=True)
        self.assertEqual(self.version, "0.1.0")
        self.assertEqual(
            updater.read_manifest(device.state / "previous", self.key)["version"],
            "0.1.1",
        )

    def test_double_failure_retains_recovery_material_and_can_be_recovered(self):
        device = self.prepare_apply()
        device.restart_and_wait.side_effect = updater.UpdateError("page failed")
        with self.assertRaisesRegex(updater.UpdateError, "administrator recovery"):
            device.apply()
        journal = json.loads((device.state / "transaction.json").read_text())
        self.assertTrue(
            (device.state / journal["directory"] / "backup/update.sig").exists()
        )
        device.restart_and_wait.side_effect = None
        device.recover()
        self.assertEqual(self.version, "0.1.0")
        self.assertFalse((device.state / "transaction.json").exists())

    def test_interrupted_transaction_blocks_background_update(self):
        device = self.device()
        device.state.mkdir()
        (device.state / "transaction.json").write_text("{}")
        device.downloader = Mock()
        with self.assertRaisesRegex(updater.UpdateError, "interrupted"):
            device.check()
        device.downloader.assert_not_called()

    def test_overlapping_operations_are_rejected(self):
        device = self.device()
        device.state.mkdir()
        with (device.state / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with self.assertRaises(updater.BusyError):
                device.check()

    def test_interrupted_transaction_cannot_be_overwritten_by_apply(self):
        device = self.prepare_apply()
        (device.state / "transaction.json").write_text('{"from":"0.1.0"}')
        with self.assertRaisesRegex(updater.UpdateError, "Recover the interrupted"):
            device.apply()
        device.require_maintenance.assert_not_called()

    def test_https_is_mandatory(self):
        with self.assertRaisesRegex(updater.UpdateError, "HTTPS"):
            updater.download(
                "http://example.invalid/package.deb", self.root / "bad", 100
            )

    def test_exact_mirror_tag_is_verified_before_package_download(self):
        device = self.device()
        folder = self.root / "release"
        self.bundle(folder, "0.2.0-rc.1")
        urls = self.feed(device, folder)
        with self.assertRaisesRegex(updater.UpdateError, "differs"):
            device.check("v0.2.0-rc.2", base="https://robot.example/releases")
        self.assertFalse(any(url.endswith(".deb") for url in urls))
        version = device.check("v0.2.0-rc.1", base="https://robot.example/releases")
        self.assertEqual(version, "0.2.0-rc.1")
        self.assertTrue(all("/v0.2.0-rc." in url for url in urls))

    def test_local_older_bundle_requires_explicit_restore(self):
        device = self.prepare_apply()
        self.version = "0.2.0"
        self.bundle(device.state / "installed", "0.2.0")
        folder = self.root / "old"
        self.bundle(folder, "0.1.0")
        device.downloader = Mock(
            side_effect=AssertionError("Offline restore must not download")
        )
        self.assertIsNone(device.check(bundle=folder))
        self.assertEqual(device.check(bundle=folder, allow_older=True), "0.1.0")
        device.apply(allow_older=True, expected_version="0.1.0")
        self.assertEqual(self.version, "0.1.0")
        self.assertIn(
            "--allow-downgrades", next(c for c in self.commands if c[0] == "apt-get")
        )
        self.assertEqual(
            updater.read_manifest(device.state / "previous", self.key)["version"],
            "0.2.0",
        )

    def test_saved_previous_can_be_restored_without_a_network(self):
        device = self.prepare_apply()
        device.apply()
        device.downloader = Mock(side_effect=AssertionError)
        device.apply(rollback=True)
        self.assertEqual(self.version, "0.1.0")

    def test_selected_stage_cannot_change_between_check_and_apply(self):
        device = self.prepare_apply()
        with self.assertRaisesRegex(updater.UpdateError, "changed"):
            device.apply(expected_version="0.1.2")
        self.assertFalse(any(c[0] == "apt-get" for c in self.commands))

    def test_background_checks_use_the_saved_mirror(self):
        device = self.device()
        updater.atomic_json(
            device.config, {"release_base": "https://robot.example/releases/"}
        )
        folder = self.root / "release"
        self.bundle(folder)
        urls = self.feed(device, folder)
        device.check()
        self.assertIn("https://robot.example/releases/latest.json", urls)
        self.assertTrue(urls[-1].startswith("https://robot.example/releases/v0.1.1/"))
