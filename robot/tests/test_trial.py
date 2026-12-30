"""No root, hardware, or systemd interaction. Exercise the installer transitions."""
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy"))
import native_trial as n

OBS = {"mode": "observe", "sample": {"control": {"actions_enabled": False}}}


class Trial(unittest.TestCase):
    def setUp(self):
        self.folder = Path(self.enterContext(TemporaryDirectory()))
        (self.folder / "migrate_profile.py").touch()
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
        self.call.side_effect = [None, None, None, RuntimeError("restart"), None, None]
        with self.assertRaisesRegex(RuntimeError, "restart"):
            n.trial(self.folder, False)
        self.assertFalse(self.drop.exists())
        self.assertEqual(self.call.call_count, 6)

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
