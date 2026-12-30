"""No root, hardware, or systemd interaction. Exercise the installer transitions."""
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy"))
import native_trial as n

OBS = {"mode": "observe", "sample": {"control": {"actions_enabled": False}}}


class Trial(unittest.TestCase):
    def setUp(self):
        self.folder = Path(self.enterContext(TemporaryDirectory()))
        binary = self.folder / "sourccey-host"
        binary.write_bytes(b"fixture")
        self.host = self.folder / "opt" / "host"
        self.host.parent.mkdir()
        self.drop = self.folder / "run" / "override.conf"
        self.enterContext(patch.object(n, "HOST", self.host))
        self.enterContext(patch.object(n, "DROP", self.drop))
        self.enterContext(patch.object(n, "preflight", return_value=("robot", binary)))
        self.call = self.enterContext(patch.object(n, "call"))
        self.status = self.enterContext(patch.object(n, "status"))

    def test_reject_transition_and_motion(self):
        for state in ({"mode": "remote"}, {"mode": "observe"}, {"mode": "full"},
                      {**OBS, "stopping": True}, {**OBS, "maintenance": {"result": "running"}},
                      {"mode": "observe", "sample": {"control": {"actions_enabled": True}}}):
            self.status.return_value = state
            with self.assertRaises(RuntimeError):
                n.trial(self.folder, True)
            self.assertFalse(self.drop.exists())
            self.call.assert_not_called()

    def test_recheck_before_switch(self):
        self.status.side_effect = [OBS, {"mode": "remote"}]
        with self.assertRaises(RuntimeError):
            n.trial(self.folder, False)
        self.assertFalse(self.host.exists())
        self.assertFalse(self.drop.exists())

    def test_rollback_on_failure(self):
        self.status.return_value = OBS
        self.call.side_effect = [None, None, RuntimeError("restart"), None, None]
        with self.assertRaisesRegex(RuntimeError, "restart"):
            n.trial(self.folder, False)
        self.assertFalse(self.drop.exists())
        self.assertEqual(self.call.call_count, 5)

    def test_trial_and_rollback(self):
        self.status.side_effect = [OBS, OBS, {**OBS, "runtime": {"implementation": "native"}}]
        n.trial(self.folder, True)
        self.assertIn("--standalone", self.drop.read_text())
        self.assertIn("UnsetEnvironment=SOURCCEY_NATIVE_GPIOCHIP", self.drop.read_text())
        self.assertIn("SOURCCEY_NATIVE_LAN=1", self.drop.read_text())
        self.assertEqual(self.host.read_bytes(), b"fixture")
        n.rollback()
        self.assertFalse(self.drop.exists())

    def test_unhealthy_host(self):
        self.status.return_value = OBS
        with patch.object(n.time, "monotonic", side_effect=[0, 16]):
            with self.assertRaisesRegex(RuntimeError, "health check"):
                n.trial(self.folder, False)
        self.assertFalse(self.drop.exists())

    def test_actual_supervisor_routing(self):
        # Load the single pure argument builder without importing Linux hardware modules.
        import ast
        import os
        source = Path(n.__file__).parent / "robot" / "manager.py"
        tree = ast.parse(source.read_text(encoding="utf-8"))
        tree.body = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name == "host_command"]
        env = {"KIOSK_PYTHON": "/opt/previous"}
        namespace = {"os": type("Params", (), {"environ": env})}
        exec(compile(tree, "manager.py", "exec"), namespace)
        route = namespace["host_command"]
        flags = ["--control-fd", "6", "--lock-fd", "5", "--status-path", "sample"]
        args = ["-m", "legacy", *flags]
        self.assertEqual(route("observe", args), ["/opt/previous", "-u", *args])
        env["SOURCCEY_NATIVE_HOST"] = "1"
        self.assertEqual(route("remote", args)[1:], ["--mode", "observe", *flags])
        self.assertEqual(route("local", args)[1:], ["--mode", "local", *flags])
        for op in ("qa", "calibrate", "full", "untorque"):
            self.assertEqual(route(op, ["task"]), ["/opt/previous", "-u", "task"])
