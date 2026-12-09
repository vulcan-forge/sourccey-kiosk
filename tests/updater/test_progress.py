import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from fixtures import updater
from progress import Progress


class ProgressTests(unittest.TestCase):
    def test_stages_keep_identity_and_error_retains_failed_stage(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "status.json"
            progress = Progress(path, "build", version="0.0.1-rc.7")
            progress.set("building", "Compiling")
            before = json.loads(path.read_text())
            progress.set("verifying", "Checking")
            progress.set("error", "Signature rejected")
            after = json.loads(path.read_text())
            self.assertEqual(before["operation_id"], after["operation_id"])
            self.assertEqual(after["failed_stage"], "verifying")
            self.assertEqual(after["source"], "build")
            self.assertGreaterEqual(after["updated_at_ms"], before["updated_at_ms"])
            self.assertEqual(path.stat().st_mode & 0o777, 0o644)
            self.assertEqual(list(path.parent.glob(".progress-*")), [])

    def test_runtime_child_resumes_active_setup_but_not_an_old_completed_one(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "status.json"
            parent = Progress(path, "download", runtime_enabled=True)
            parent.set("repairing_runtime", "Installing")
            child = Progress(path, "runtime", resume=True)
            child.set("repairing_runtime", "Checking packages")
            self.assertEqual(child.data["operation_id"], parent.data["operation_id"])
            self.assertEqual(child.data["source"], "download")
            child.set("runtime_installed", "Done")
            next_operation = Progress(path, "runtime", resume=True)
            self.assertNotEqual(
                next_operation.data["operation_id"], child.data["operation_id"]
            )

    def test_download_reports_received_bytes_without_fake_overall_progress(self):
        with tempfile.TemporaryDirectory() as folder:
            content = b"x" * 90000
            received = []
            with patch.object(updater.urllib.request, "build_opener") as opener:
                opener.return_value.open.return_value = io.BytesIO(content)
                updater.download(
                    "https://example.invalid/package.deb",
                    Path(folder) / "package",
                    len(content),
                    progress=received.append,
                )
            self.assertEqual(received[0], 0)
            self.assertEqual(received[-1], len(content))
            self.assertEqual((Path(folder) / "package").read_bytes(), content)
            self.assertTrue(all(0 <= n <= len(content) for n in received))

    def test_offline_prerelease_cache_contains_the_verified_bytes_and_is_removed(self):
        with tempfile.TemporaryDirectory() as folder:
            package = Path(folder) / "sourccey-kiosk_0.0.1-rc.8_arm64.deb"
            package.write_bytes(b"verified-package-fixture")
            manifest = {"package": {"deb_version": "0.0.1~rc.8"}}
            with updater.cached_archives(package, manifest) as archives:
                expected = archives / "sourccey-kiosk_0.0.1~rc.8_arm64.deb"
                self.assertEqual(expected.read_bytes(), package.read_bytes())
                self.assertNotEqual(expected, package)
            self.assertFalse(archives.exists())
            self.assertEqual(package.read_bytes(), b"verified-package-fixture")
