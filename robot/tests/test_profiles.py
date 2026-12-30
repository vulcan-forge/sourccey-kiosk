"""Provisioning compatibility checks. No hardware or privileged paths."""
import ast
import json
import sys
import tempfile
import unittest
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "deploy"))
from migrate_profile import migrate


class Profiles(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.old = self.home / ".cache/huggingface/lerobot"
        self.new = self.home / ".local/share/sourccey"
        self.identity = self.home / ".config/sourccey-kiosk/device-id.json"
        self.pair = "pairing/staging/vulcan_app_credentials.json"

    def test_preserve_native_and_import_only_missing_files(self):
        keys = [self.pair, "calibration/robots/sourccey_follower/sourccey_left.json",
                "calibration/robots/sourccey_z_actuator/sourccey_z_actuator.json"]
        for key in keys:
            source = self.old / key
            source.parent.mkdir(parents=True, exist_ok=True)
            source.write_text('{"version":1}')
        migrate(self.home)
        identity = uuid.UUID(json.loads(self.identity.read_text()))
        for key in keys:
            self.assertEqual(json.loads((self.new / key).read_text()), {"version": 1})
        (self.new / self.pair).write_text('{"version":2}')
        migrate(self.home)
        self.assertEqual(json.loads((self.new / self.pair).read_text()), {"version": 2})
        self.assertEqual(json.loads((self.old / self.pair).read_text()), {"version": 1})
        self.assertEqual(uuid.UUID(json.loads(self.identity.read_text())), identity)

    def test_reject_broken_profiles_without_creating_destination(self):
        source = self.old / self.pair
        source.parent.mkdir(parents=True)
        for value in ("{", "[]", '{"v":NaN}', "{}" + " " * 65536):
            source.write_text(value)
            with self.assertRaises(ValueError):
                migrate(self.home)
            self.assertFalse((self.new / self.pair).exists())
            self.assertFalse(list(self.new.rglob("tmp*")))

    def test_runtime_and_provisioning_are_independent_of_robot_python_packages(self):
        for folder in ("deploy", "setup"):
            for script in (ROOT / folder).rglob("*.py"):
                if ".venv" in script.parts:
                    continue
                for node in ast.walk(ast.parse(script.read_bytes())):
                    if isinstance(node, ast.ImportFrom):
                        names = [node.module or ""]
                    elif isinstance(node, ast.Import):
                        names = [a.name for a in node.names]
                    else:
                        continue
                    self.assertFalse(any(n.startswith(("lerobot", "torch")) for n in names), script)
