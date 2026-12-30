"""Exercise the listener in memory without a robot, network or package manager."""

import sys
import unittest
from contextlib import nullcontext
from pathlib import Path
from types import ModuleType
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/robot"))
# The mocked listener never calls Unix account or lock APIs. Leave them
# unavailable on Windows without changing imports elsewhere in the suite.
with (patch.dict(sys.modules, fcntl=ModuleType("fcntl"), pwd=ModuleType("pwd"))
      if sys.platform == "win32" else nullcontext()):
    import station


class DiscoveryTests(unittest.TestCase):
    def test_discovery_thermal_read_skips_device_inventory(self):
        with (
            patch.object(station, "number", return_value=42500),
            patch.object(station.Path, "glob", return_value=[]),
            patch.object(station.Path, "exists", side_effect=AssertionError("device probe")),
            patch.object(station.Path, "read_text", side_effect=AssertionError("audio probe")),
        ):
            self.assertEqual(station.thermal_info()["temperature_celsius"], 42.5)
