import contextlib
import io
import json
import socket
import socketserver
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/robot"))
import control


class TerminalControl(unittest.TestCase):
    """Exercise the terminal client against the native newline-framed IPC contract."""

    def setUp(self):
        self.state = {
            "protocol": 1,
            "epoch": "epoch-from-status",
            "mode": "observe",
            "sample": {"pid": 123, "control": {"actions_enabled": False}},
            "runtime": {"implementation": "native", "version": "0.1.0"},
        }
        self.requests = []
        self.acknowledge = True
        self.failure = None
        terminal = self

        class Host(socketserver.StreamRequestHandler):
            def handle(self):
                request = json.loads(self.rfile.readline(4001))
                terminal.requests.append(request)
                if request["op"] == "status":
                    reply = {"data": terminal.state}
                elif terminal.failure:
                    reply = {"error": terminal.failure}
                else:
                    if terminal.acknowledge:
                        enabled = request["op"] == "remote"
                        terminal.state["mode"] = "remote" if enabled else "observe"
                        terminal.state["sample"] = {
                            "pid": 123,
                            "control": {"actions_enabled": enabled},
                        }
                    reply = {"data": {"session": "private"}}
                self.wfile.write(json.dumps(reply).encode() + b"\n")

        if hasattr(socketserver, "UnixStreamServer"):
            folder = tempfile.TemporaryDirectory()
            self.addCleanup(folder.cleanup)
            server = socketserver.UnixStreamServer(
                str(Path(folder.name) / "control"), Host
            )
        else:
            # Test only. Windows Python has no AF_UNIX. Redirect the client to
            # an ephemeral loopback listener while retaining real stream I/O.
            server = socketserver.TCPServer(("127.0.0.1", 0), Host)

            class Loopback(socket.socket):
                def connect(self, address):
                    if address == "missing":
                        raise FileNotFoundError
                    super().connect(server.server_address)

            self.enterContext(
                patch.object(
                    control,
                    "socket",
                    SimpleNamespace(
                        AF_UNIX=socket.AF_INET,
                        SOCK_STREAM=socket.SOCK_STREAM,
                        socket=Loopback,
                    ),
                )
            )
        self.enterContext(patch.object(control, "CONTROL", server.server_address))
        worker = threading.Thread(
            target=server.serve_forever, args=(0.01,), daemon=True
        )
        worker.start()
        self.addCleanup(worker.join, 2)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)

    def invoke(self, *args):
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            result = control.main(args)
        return result, stdout.getvalue(), stderr.getvalue()

    def test_terminal_start_stop_retains_host_and_observations(self):
        result, output, error = self.invoke("start")
        self.assertEqual((result, error), (0, ""))
        self.assertIn("Waiting for commands", output)
        result, output, error = self.invoke("stop")
        self.assertEqual((result, error), (0, ""))
        self.assertIn("Actions disabled", output)
        self.assertIn("Observations: running", output)
        self.assertEqual(
            [r for r in self.requests if r["op"] != "status"],
            [
                {"op": "remote", "confirmed": True, "epoch": "epoch-from-status"},
                {"op": "disarm"},
            ],
        )
        self.assertNotIn("private", output)

    def test_status_is_read_only_and_hides_session_tokens(self):
        result, output, error = self.invoke("status", "--json")
        self.assertEqual((result, error), (0, ""))
        value = json.loads(output)
        self.assertFalse(value["actions_enabled"])
        self.assertTrue(value["observations_running"])
        self.assertNotIn("epoch", value)
        self.assertNotIn("session", value)
        self.assertTrue(all(r["op"] == "status" for r in self.requests))

    def test_start_does_not_take_over_existing_workstation_owner(self):
        self.state["mode"] = "remote"
        self.state["sample"]["control"].update(actions_enabled=True, owner="lan")
        result, output, error = self.invoke("start")
        self.assertEqual((result, error), (0, ""))
        self.assertIn("control owner: lan", output)
        self.assertTrue(all(r["op"] == "status" for r in self.requests))

    def test_stale_confirmation_cannot_enable_actions(self):
        self.failure = "Session changed. Confirm again."
        result, output, error = self.invoke("start")
        self.assertEqual(result, 1)
        self.assertIn("Session changed", error)
        self.assertEqual([r["op"] for r in self.requests], ["status", "remote"])

    def test_unacknowledged_start_reports_timeout_instead_of_success(self):
        self.acknowledge = False
        result, output, error = self.invoke("start", "--timeout", "0.01")
        self.assertEqual(result, 1)
        self.assertNotIn("Waiting for commands", output)
        self.assertIn("not confirmed", error)

    def test_stop_still_disarms_when_telemetry_is_stale(self):
        self.state["mode"] = "remote"
        self.state["sample"] = {}
        result, output, error = self.invoke("stop")
        self.assertEqual((result, error), (0, ""))
        self.assertIn("Actions disabled", output)

    def test_missing_service_is_actionable_and_nonzero(self):
        with patch.object(control, "CONTROL", "missing"):
            result, output, error = self.invoke("status")
        self.assertEqual(result, 1)
        self.assertIn("Host is not running", error)

    def test_calibration_is_not_interrupted_or_replaced(self):
        self.state["mode"] = "calibrate"
        for command in ("start", "stop"):
            result, output, error = self.invoke(command)
            self.assertEqual(result, 1)
            self.assertIn("Another operation", error)
        self.assertTrue(all(r["op"] == "status" for r in self.requests))
