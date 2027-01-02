import json
import subprocess
import sys
from pathlib import Path
from unittest.mock import Mock, patch

from fixtures import ROOT, ReleaseFixture, updater

sys.path.insert(0, str(ROOT / "deploy/robot"))
import station


class Settings(ReleaseFixture):
    def test_network_details_group_addresses_by_adapter(self):
        links = [
            {"ifname": "lo", "address": "00:00:00:00:00:00"},
            {"ifname": "eth0", "address": "02:00:00:00:00:02"},
            {
                "ifname": "wlan0",
                "address": "02:00:00:00:00:01",
                "addr_info": [
                    {"local": "192.0.2.7", "scope": "global"},
                    {"local": "2001:db8::7", "scope": "global"},
                    {"local": "fe80::7", "scope": "link"},
                ],
            },
        ]
        devices = [["wlan0", "wifi"], ["eth0", "ethernet"], ["lo", "loopback"]]
        with patch.object(subprocess, "check_output", return_value=json.dumps(links)):
            addresses = station.interface_addresses(devices)
        self.assertEqual(set(addresses), {"wlan0", "eth0"})
        self.assertEqual(addresses["wlan0"]["ips"], ["192.0.2.7", "2001:db8::7"])
        self.assertEqual(addresses["eth0"], {"mac": "02:00:00:00:00:02", "ips": []})
        with patch.object(subprocess, "check_output", side_effect=OSError):
            self.assertEqual(station.interface_addresses(devices), {})

    def test_speakers_require_a_playback_device(self):
        for pcm, playback, capture in (
            ("00-00: USB Audio : capture 1", False, True),
            ("00-00: USB Audio : playback 1 : capture 1", True, True),
            ("00-00: USB Audio : playback 0", False, False),
        ):
            with self.subTest(pcm=pcm), patch.object(Path, "read_text", return_value=pcm):
                devices = station.system_info()["devices"]
                self.assertEqual(devices["audio"], playback)
                self.assertEqual(devices["microphone"], capture)
        with patch.object(Path, "read_text", side_effect=OSError):
            devices = station.system_info()["devices"]
            self.assertFalse(devices["audio"])
            self.assertFalse(devices["microphone"])

    def runtime_device(self):
        device = self.device()

        def runner(args, **kwargs):
            self.commands.append(args)
            return subprocess.CompletedProcess(
                args,
                0,
                "arm64\n" if args[:2] == ["dpkg", "--print-architecture"] else "",
                "",
            )

        device.runner = runner
        return device

    def test_saved_hotspot_is_private_and_only_revealed_explicitly(self):
        status = {
            "devices": [],
            "wifi": [],
            "saved": [],
            "ip": "",
            "hotspot": {"active": False},
        }
        with (
            patch.object(station, "SETTINGS", self.root),
            patch.object(station, "network", return_value=status),
            patch.object(station, "nm") as nm,
        ):
            reply = station.handle(
                {
                    "op": "saveHotspot",
                    "name": "Robot network",
                    "password": "test-network-secret",
                }
            )
            self.assertNotIn("test-network-secret", json.dumps(reply))
            nm.assert_not_called()
            self.assertEqual((self.root / "hotspot.json").stat().st_mode & 0o777, 0o600)
            self.assertEqual(
                station.handle({"op": "hotspotSecret"}),
                {"password": "test-network-secret"},
            )
            # Starting later uses the saved password through a private stdin file, never argv.
            captured = []

            def activate(*args):
                captured.append(args)
                if "passwd-file" in args:
                    self.assertIn("test-network-secret", Path(args[-1]).read_text())

            nm.side_effect = activate
            station.handle({"op": "hotspot"})
            self.assertFalse(
                any("test-network-secret" in str(args) for args in captured)
            )
            self.assertEqual(
                json.loads((self.root / "hotspot.json").read_text())["ssid"],
                "Robot network",
            )

    def test_failed_hotspot_activation_preserves_saved_credentials(self):
        original = {"ssid": "Old robot network", "password": "old-network-secret"}
        with patch.object(station, "SETTINGS", self.root):
            station.save(self.root / "hotspot.json", original)

            def failed(*args):
                if args[:2] == ("connection", "up"):
                    raise ValueError("Failed to activate")

            with patch.object(station, "nm", side_effect=failed):
                with self.assertRaises(ValueError):
                    station.start_hotspot("New robot network", "new-network-secret")
            self.assertEqual(station.read(self.root / "hotspot.json", {}), original)

    def test_leaving_hotspot_reconnects_an_infrastructure_profile(self):
        ap, client = (
            "11111111-1111-4111-8111-111111111111",
            "22222222-2222-4222-8222-222222222222",
        )

        def nm(*args):
            if args[:2] == ("-f", "UUID,TYPE,TIMESTAMP"):
                return f"{ap}:802-11-wireless:999\n{client}:802-11-wireless:100\n"
            if args[:2] == ("-g", "802-11-wireless.mode"):
                return "ap" if args[-1] == ap else "infrastructure"
            return ""

        with (
            patch.object(station, "SETTINGS", self.root),
            patch.object(
                station,
                "network",
                return_value={"hotspot": {"active": True, "uuid": ap}},
            ),
            patch.object(station, "nm", side_effect=nm) as command,
        ):
            station.handle({"op": "wifiMode"})
            command.assert_any_call("connection", "down", "uuid", ap)
            command.assert_any_call("connection", "up", "uuid", client)
            self.assertNotIn(
                ("connection", "up", "uuid", ap),
                [c.args for c in command.call_args_list],
            )

    def test_custom_environment_pairing_keeps_device_tokens_out_of_ui(self):
        with (
            patch.object(station, "SETTINGS", self.root),
            patch.object(station, "CACHE", self.root),
            patch.object(
                station,
                "request",
                return_value={
                    "protocol": "vulcan-robot/v1",
                    "bridgeId": "bridge",
                    "robotId": "bridge:robot",
                    "token": "test-device-secret",
                },
            ) as request,
        ):
            station.handle(
                {
                    "op": "environment",
                    "name": "local",
                    "api": "http://192.168.1.220:3000",
                    "portal": "http://192.168.1.220:3000",
                }
            )
            result = station.handle({"op": "pair", "name": "a" * 32})
            self.assertEqual(
                request.call_args.args[0],
                "http://192.168.1.220:3000/api/v1/bridge/pair",
            )
            self.assertNotIn("test-device-secret", json.dumps(result))
            self.assertTrue(
                station.read(station.credentials(), {})["allow_insecure_local"]
            )
            self.assertEqual(
                station.handle({"op": "environmentStatus"})["environment"], "local"
            )

    def test_custom_origins_reject_plaintext_public_hosts_and_credential_urls(self):
        for value in (
            "http://example.com",
            "https://user:secret@example.com",
            "https://example.com/path",
            "https://example.com/?token=secret",
            "http://0.0.0.0",
        ):
            with self.subTest(value=value), self.assertRaises(ValueError):
                station.origin(value)
        self.assertEqual(
            station.origin("http://192.168.1.220:3000/"), "http://192.168.1.220:3000"
        )

    def test_runtime_repair_requires_maintenance_before_any_service_change(self):
        device = self.runtime_device()
        device.require_maintenance = Mock(
            side_effect=updater.UpdateError("No maintenance")
        )
        with self.assertRaises(updater.UpdateError):
            device.repair_runtime()
        self.assertFalse(
            any(args[0] in ("systemctl", "/usr/bin/python3") for args in self.commands)
        )

    def test_runtime_repair_uses_the_bundled_installer_and_restarts_disarmed(self):
        device = self.runtime_device()
        device.require_maintenance = Mock()
        device.user = Mock(return_value=Mock(pw_name="testrobot"))
        check = {"version": "0.1.1", "checked_at": 123}
        device.status("ready", "Ready", version="0.1.1", stable_check=check)
        device.repair_runtime()
        result = json.loads((device.public / "status.json").read_text())
        self.assertEqual(result["stable_check"], check)
        self.assertEqual(result["ready_version"], "0.1.1")
        self.assertNotIn("version", result)
        self.assertIn(["systemctl", "stop", "sourccey-host.service"], self.commands)
        self.assertIn(
            [
                "/usr/bin/python3",
                "-I",
                "/usr/lib/sourccey-kiosk/provision/runtime_setup.py",
                "testrobot",
            ],
            self.commands,
        )
        self.assertEqual(
            self.commands[-1], ["systemctl", "start", "sourccey-host.service"]
        )
        self.assertEqual(
            json.loads((device.public / "status.json").read_text())["state"],
            "runtime_installed",
        )

    def test_failed_runtime_install_leaves_the_host_stopped(self):
        device = self.runtime_device()
        device.require_maintenance = Mock()
        device.user = Mock(return_value=Mock(pw_name="testrobot"))
        runner = device.runner

        def failed(args, **kwargs):
            if args[0] == "/usr/bin/python3":
                raise updater.UpdateError("dependency install failed")
            return runner(args, **kwargs)

        device.runner = failed
        with self.assertRaises(updater.UpdateError):
            device.repair_runtime()
        self.assertNotIn(["systemctl", "start", "sourccey-host.service"], self.commands)

    def test_reinstall_preserves_the_previous_release_and_verified_current_bundle(self):
        device = self.device()
        current = device.state / "installed"
        previous = device.state / "previous"
        self.bundle(current, "0.1.0")
        self.bundle(previous, "0.0.9")
        previous_manifest = (previous / "update.json").read_bytes()
        device.require_maintenance = Mock()
        device.session = Mock()
        device.restart_and_wait = Mock()
        device.apply(reinstall=True)
        self.assertEqual((previous / "update.json").read_bytes(), previous_manifest)
        self.assertTrue((current / "update.sig").exists())
        self.assertEqual(updater.read_manifest(current, self.key)["version"], "0.1.0")
        device.restart_and_wait.assert_called_once_with("0.1.0")
        self.assertEqual(
            json.loads((device.public / "status.json").read_text())["message"],
            "The kiosk was reinstalled.",
        )

    def test_settings_show_recent_redacted_maintenance_failures_first(self):
        log = self.root / "runtime.log"
        log.write_text("older runtime output")
        (self.root / "logs-since.json").write_text("123")
        with (
            patch.object(station, "SETTINGS", self.root),
            patch.object(station, "RUNTIME_LOG", log),
            patch.object(subprocess, "check_output") as journal,
        ):
            journal.side_effect = [
                "kiosk",
                "Maintenance qa at right shoulder_pan failed: timeout\n"
                "Maintenance qa right shoulder_pan id=7 outbound samples=[2036, 2037]\n"
                "Maintenance qa imu passed\npassword=private",
            ]
            result = station.handle({"op": "logs", "maintenanceFirst": True})
            self.assertTrue(result.startswith("Maintenance qa at right shoulder_pan"))
            self.assertIn("older runtime output", result)
            self.assertIn("samples=[2036, 2037]", result)
            self.assertIn("imu passed", result)
            self.assertIn("--grep=^Maintenance ", journal.call_args.args[0])
            self.assertIn("--reverse", journal.call_args.args[0])
            self.assertNotIn("private", result)
            self.assertIn("--unit=sourccey-host.service", journal.call_args.args[0])
            for call in journal.call_args_list:
                self.assertIn("--since=@123", call.args[0])
            journal.side_effect = ["kiosk", subprocess.CalledProcessError(1, "journalctl")]
            self.assertIn("kiosk", station.handle({"op": "logs", "maintenanceFirst": True}))
            journal.side_effect = ["live"]
            self.assertIn("live", station.handle({"op": "logs"}))

    def test_log_clear_truncates_only_the_fixed_regular_log(self):
        log = self.root / "runtime.log"
        log.write_text("old log content")
        with (
            patch.object(station, "SETTINGS", self.root),
            patch.object(station, "RUNTIME_LOG", log),
        ):
            station.handle({"op": "clearLogs"})
        self.assertEqual(log.read_text(), "")
        self.assertTrue((self.root / "logs-since.json").exists())

    def test_log_clear_cannot_follow_a_symlink(self):
        target = self.root / "preserved.txt"
        target.write_text("preserve me")
        log = self.root / "runtime.log"
        log.symlink_to(target)
        with (
            patch.object(station, "SETTINGS", self.root),
            patch.object(station, "RUNTIME_LOG", log),
            self.assertRaises(OSError),
        ):
            station.handle({"op": "clearLogs"})
        self.assertEqual(target.read_text(), "preserve me")
