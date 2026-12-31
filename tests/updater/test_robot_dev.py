import contextlib
import io
import json
import os
import shutil
import socketserver
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import robot_dev


class ManagedDevelopment(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.calls = []
        self.host = {"protocol": 1, "mode": "remote", "runtime": {"implementation": "native", "version": "0.1.0"},
                     "sample": {"pid": 123, "control": {"actions_enabled": True, "owner": "lan"}}}
        self.requests = []
        test = self

        class Handler(socketserver.StreamRequestHandler):
            def handle(self):
                request = json.loads(self.rfile.readline())
                test.requests.append(request)
                self.wfile.write(json.dumps({"data": test.host}).encode() + b"\n")

        self.server = socketserver.UnixStreamServer(str(self.root / "control"), Handler)
        thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        thread.start()

        def close():
            self.server.shutdown()
            self.server.server_close()
            thread.join(timeout=2)

        self.addCleanup(close)
        for change in (
            patch.object(robot_dev, "ROOT", self.root),
            patch.object(robot_dev, "CONTROL", self.root / "control"),
            patch.dict(os.environ, XDG_RUNTIME_DIR=str(self.root), INVOCATION_ID="test-invocation"),
        ):
            change.start()
            self.addCleanup(change.stop)

    def pins(self):
        return {"implementation": "native", "version": "0.1.0", "protocol_version": 3}

    def test_compatibility_is_checked_without_sending_any_action_request(self):
        robot_dev.compatible(robot_dev.host_status(), self.pins())
        with self.assertRaisesRegex(robot_dev.DevError, "Runtime mismatch"):
            robot_dev.compatible(robot_dev.host_status(), dict(self.pins(), version="0.2.0"))
        self.host["protocol"] = 2
        with self.assertRaisesRegex(robot_dev.DevError, "protocol"):
            robot_dev.compatible(robot_dev.host_status(), self.pins())
        self.assertEqual(self.requests, [{"op": "status"}] * 3)
        self.assertTrue(self.host["sample"]["control"]["actions_enabled"])

    def test_repeated_start_is_a_noop_and_does_not_claim_or_enable_actions(self):
        with (
            patch.object(robot_dev, "active", return_value=True),
            patch.object(robot_dev, "read_lease", return_value={"checkout": str(self.root)}),
            patch.object(robot_dev, "preflight") as preflight,
            patch.object(robot_dev.subprocess, "run") as commands,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            robot_dev.start()
            robot_dev.start()
        preflight.assert_not_called()
        commands.assert_not_called()
        self.assertEqual(self.requests, [])

    def test_mismatched_installed_pins_block_handover_before_ui_or_host_changes(self):
        source = self.root / "deploy/robot/runtime.json"
        source.parent.mkdir(parents=True)
        source.write_text(json.dumps(self.pins()))
        installed = self.root / "installed-pins.json"
        installed.write_text(json.dumps(dict(self.pins(), version="0.2.0")))
        binary = self.root / "installed-ui"
        binary.touch()
        with (
            patch.object(robot_dev, "INSTALLED_PINS", installed),
            patch.object(robot_dev, "INSTALLED_BINARY", binary),
            patch.object(robot_dev, "active", return_value=True),
            patch.object(robot_dev.os, "geteuid", return_value=1000),
            patch.object(robot_dev, "systemctl") as commands,
        ):
            with self.assertRaisesRegex(robot_dev.DevError, "runtime specifications differ"):
                robot_dev.preflight()
        commands.assert_not_called()
        self.assertEqual(self.requests, [])

    def test_another_checkout_cannot_start_a_second_development_ui(self):
        with (
            patch.object(robot_dev, "active", return_value=True),
            patch.object(robot_dev, "read_lease", return_value={"checkout": "/different"}),
            patch.object(robot_dev.subprocess, "run") as commands,
        ):
            with self.assertRaisesRegex(robot_dev.DevError, "Another checkout"):
                robot_dev.start()
        commands.assert_not_called()

    def test_failed_build_restores_installed_ui_without_touching_the_host(self):
        tools = self.root / ".local/dev-tools/bin"
        tools.mkdir(parents=True)
        cargo = tools / "cargo"
        cargo.write_text("#!/bin/sh\nexit 42\n")
        cargo.chmod(0o755)
        with (
            patch.object(robot_dev, "preflight"),
            patch.object(robot_dev, "systemctl", side_effect=lambda *args, **kw: self.calls.append(args)),
            patch.object(robot_dev.subprocess, "check_output", return_value="source-commit\n"),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            self.assertEqual(robot_dev.worker(), 42)
            self.assertEqual(self.calls, [("mask", "--runtime", robot_dev.INSTALLED)])
            robot_dev.restore()
            robot_dev.restore()  # Cleanup after stop/failure is idempotent.
        self.assertEqual(self.calls, [
            ("mask", "--runtime", robot_dev.INSTALLED),
            ("unmask", "--runtime", robot_dev.INSTALLED),
            ("start", robot_dev.INSTALLED),
        ])
        self.assertEqual(self.requests, [{"op": "status"}])
        self.assertEqual(self.host["sample"]["pid"], 123)
        self.assertTrue(self.host["sample"]["control"]["actions_enabled"])
        self.assertFalse((robot_dev.runtime() / "lease.json").exists())

    def test_cleanup_does_not_restore_a_different_invocation(self):
        robot_dev.save(robot_dev.runtime() / "lease.json", {"invocation_id": "other"})
        with patch.object(robot_dev, "systemctl") as commands:
            with self.assertRaisesRegex(robot_dev.DevError, "different"):
                robot_dev.restore()
        commands.assert_not_called()

    def test_stopping_an_inactive_preview_is_a_noop(self):
        with (
            patch.object(robot_dev, "active", return_value=False),
            patch.object(robot_dev, "systemctl") as commands,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            self.assertEqual(robot_dev.main(["stop"]), 0)
        commands.assert_not_called()

    def test_standard_user_rust_is_found_in_a_minimal_ssh_path(self):
        cargo = self.root / "home/.cargo/bin/cargo"
        cargo.parent.mkdir(parents=True)
        cargo.write_text("#!/bin/sh\nexit 0\n")
        cargo.chmod(0o755)
        with patch.object(Path, "home", return_value=self.root / "home"), patch.dict(os.environ, PATH="/usr/bin:/bin"):
            env = robot_dev.environment()
        self.assertEqual(shutil.which("cargo", path=env["PATH"]), str(cargo))

    def test_status_does_not_treat_old_readiness_as_current_dev(self):
        robot_dev.save(robot_dev.runtime() / "lease.json", {"invocation_id": "new", "checkout": str(self.root)})
        robot_dev.save(robot_dev.runtime() / "ready.json", {"invocation_id": "old", "pid": os.getpid()})
        with patch.object(robot_dev, "active", return_value=True):
            value = robot_dev.status()
        self.assertFalse(value["dev_ui_loaded"])
        self.assertEqual(value["host_pid"], 123)
        self.assertEqual(value["control_owner"], "lan")
        self.assertEqual(self.requests, [{"op": "status"}])
