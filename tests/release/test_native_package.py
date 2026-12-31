import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/release"))
import native_package


class NativePackageTests(unittest.TestCase):
    def test_rejects_wrong_architecture_and_non_executable(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "ui"
            header = bytearray(64)
            header[:6] = b"\x7fELF\x02\x01"
            header[18] = 62
            path.write_bytes(header)
            path.chmod(0o755)
            with self.assertRaises(ValueError):
                native_package.require_arm64(path)
            header[18] = 183
            path.write_bytes(header)
            native_package.require_arm64(path)
            path.chmod(0o644)
            with self.assertRaises(ValueError):
                native_package.require_arm64(path)

    def test_linux_launchers_and_package_hooks(self):
        for name in ("postinst", "postrm", "session/sourccey-kiosk", "session/sourccey-kiosk-session"):
            path = ROOT / "deploy" / name
            with self.subTest(file=name):
                native_package.check_script(path)
        with tempfile.TemporaryDirectory() as tmp:
            broken = Path(tmp) / "broken"
            broken.write_bytes(b"#!/bin/sh\r\nexit 0\r\n")
            broken.chmod(0o755)
            with self.assertRaisesRegex(ValueError, "line endings"):
                native_package.check_script(broken)
