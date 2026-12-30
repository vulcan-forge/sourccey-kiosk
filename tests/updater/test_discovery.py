"""Exercise the listener in memory without a robot, network or package manager."""

import json
import sys
import threading
import unittest
from contextlib import nullcontext
from pathlib import Path
from types import ModuleType
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/robot"))
# The mocked listener never calls Unix account or lock APIs. Leave them
# unavailable on Windows without changing imports elsewhere in the suite.
with (patch.dict(sys.modules, fcntl=ModuleType("fcntl"), pwd=ModuleType("pwd"))
      if sys.platform == "win32" else nullcontext()):
    import manager
    import station


class DiscoveryTests(unittest.TestCase):
    def test_slow_package_lookup_never_blocks_live_replies(self):
        started, release = threading.Event(), threading.Event()
        peer = ("192.168.5.8", 4567)
        replies = []

        def slow_version():
            started.set()
            if release.wait(2):
                return "1.2.3"
            return "timed-out"

        def packets():
            self.assertTrue(started.wait(1))
            yield b"unrecognized", peer
            yield manager.MAGIC.encode(), peer
            yield manager.MAGIC.encode(), peer

        def send(body, destination):
            self.assertEqual(destination, peer)
            replies.append(json.loads(body))

        supervisor = Mock(guard=threading.RLock())
        supervisor.status.side_effect = [
            {"mode": "observe", "sample": {"pid": 1}},
            {"mode": "remote", "sample": {"control": {"actions_enabled": True}}},
        ]
        with (
            patch.object(manager.socket, "socket") as socket,
            patch.object(manager, "manager", supervisor),
            patch.object(manager, "device_id", return_value="test-id") as read_id,
            patch.object(manager, "kiosk_version", side_effect=slow_version) as version,
            patch.object(manager, "thermal_info", return_value={"temperature_celsius": None}),
            patch.object(manager, "pairing_peer", return_value=False),
        ):
            udp = socket.return_value.__enter__.return_value
            udp.recvfrom.side_effect = packets()
            udp.sendto.side_effect = send
            try:
                with self.assertRaises(StopIteration):
                    manager.discovery()
            finally:
                release.set()
            read_id.assert_called_once()
            version.assert_called_once()
        self.assertEqual([r["id"] for r in replies], ["test-id", "test-id"])
        self.assertEqual([r["actions_enabled"] for r in replies], [False, True])
        self.assertTrue(all(r["kiosk_version"] is None for r in replies))

    def test_discovery_thermal_read_skips_device_inventory(self):
        with (
            patch.object(station, "number", return_value=42500),
            patch.object(station.Path, "glob", return_value=[]),
            patch.object(station.Path, "exists", side_effect=AssertionError("device probe")),
            patch.object(station.Path, "read_text", side_effect=AssertionError("audio probe")),
        ):
            self.assertEqual(station.thermal_info()["temperature_celsius"], 42.5)
