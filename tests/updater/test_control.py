import contextlib
import io
import json
import socketserver
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/robot"))
import control
import manager


class TerminalControl(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.host = manager.Supervisor()
        self.host.process = Mock(pid=123, poll=Mock(return_value=None))
        self.host.mode = "observe"
        self.host.observation_host = True
        self.host.channel = Mock(side_effect=None)
        self.host.channel.send.side_effect = self.acknowledge
        self.report(False)
        for target, value in (
            ("manager.manager", self.host),
            ("manager.RUN", self.root),
            ("control.CONTROL", self.root / "control"),
        ):
            change = patch(target, value)
            change.start()
            self.addCleanup(change.stop)
        server = socketserver.UnixStreamServer(str(control.CONTROL), manager.Handler)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()

        def close():
            server.shutdown()
            server.server_close()
            worker.join(timeout=2)

        self.addCleanup(close)

    def report(self, enabled, owner=None, error=""):
        (self.root / "sample").write_text(json.dumps({
            "pid": 123,
            "at": time.monotonic(),
            "control": {
                "actions_enabled": enabled,
                "owner": owner,
                "request_id": self.host.control_request,
                "error": error,
            },
        }))

    def acknowledge(self, packet):
        value = json.loads(packet)
        self.host.control_request = value["request_id"]
        self.report(value["actions"])

    def invoke(self, *args):
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            result = control.main(args)
        return result, stdout.getvalue(), stderr.getvalue()

    def test_terminal_start_stop_retains_host_and_observations(self):
        process = self.host.process
        result, output, error = self.invoke("start")
        self.assertEqual((result, error), (0, ""))
        self.assertIn("Waiting for commands", output)
        self.assertIs(self.host.process, process)
        result, output, error = self.invoke("stop")
        self.assertEqual((result, error), (0, ""))
        self.assertIn("Actions disabled", output)
        self.assertIn("Observations: running", output)
        self.assertIs(self.host.process, process)
        process.send_signal.assert_not_called()
        self.assertIsNone(self.host.session)
        self.assertEqual([json.loads(c.args[0])["actions"] for c in self.host.channel.send.call_args_list], [True, False])

    def test_status_is_read_only_and_hides_session_tokens(self):
        result, output, error = self.invoke("status", "--json")
        self.assertEqual((result, error), (0, ""))
        value = json.loads(output)
        self.assertFalse(value["actions_enabled"])
        self.assertTrue(value["observations_running"])
        self.assertNotIn("epoch", value)
        self.assertNotIn("session", value)
        self.host.channel.send.assert_not_called()

    def test_start_does_not_take_over_existing_workstation_owner(self):
        self.host.mode = "remote"
        self.report(True, "lan")
        result, output, error = self.invoke("start")
        self.assertEqual((result, error), (0, ""))
        self.assertIn("control owner: lan", output)
        self.host.channel.send.assert_not_called()

    def test_stale_confirmation_cannot_enable_actions(self):
        original = self.host.handle

        def changed(request):
            if request["op"] == "remote":
                self.host.epoch = "changed-after-status"
            return original(request)

        with patch.object(self.host, "handle", side_effect=changed):
            result, output, error = self.invoke("start")
        self.assertEqual(result, 1)
        self.assertIn("Session changed", error)
        self.host.channel.send.assert_not_called()

    def test_unacknowledged_start_reports_timeout_instead_of_success(self):
        self.host.channel.send.side_effect = None
        result, output, error = self.invoke("start", "--timeout", "0.01")
        self.assertEqual(result, 1)
        self.assertNotIn("Waiting for commands", output)
        self.assertIn("not confirmed", error)

    def test_stop_still_disarms_when_telemetry_is_stale(self):
        self.host.mode = "remote"
        (self.root / "sample").unlink()
        result, output, error = self.invoke("stop")
        self.assertEqual((result, error), (0, ""))
        self.assertIn("Actions disabled", output)

    def test_missing_service_is_actionable_and_nonzero(self):
        with patch.object(control, "CONTROL", self.root / "missing"):
            result, output, error = self.invoke("status")
        self.assertEqual(result, 1)
        self.assertIn("Host is not running", error)

    def test_calibration_is_not_interrupted_or_replaced(self):
        self.host.mode = "calibrate"
        self.host.observation_host = False
        for command in ("start", "stop"):
            result, output, error = self.invoke(command)
            self.assertEqual(result, 1)
            self.assertIn("Another operation", error)
        self.host.channel.send.assert_not_called()
