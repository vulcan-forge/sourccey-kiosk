import importlib.util
import json
import sys
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/updater"))
from fixtures import ReleaseFixture, updater

spec = importlib.util.spec_from_file_location(
    "release_tools", ROOT / "scripts/release/release.py"
)
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class ReleaseTests(ReleaseFixture):
    def test_current_repository_version_is_consistent(self):
        version = json.loads((ROOT / "package.json").read_text())["version"]
        self.assertEqual(release.validate("v" + version), version)

    def test_mismatched_tag_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "same version"):
            release.validate("v999.0.0")

    def test_signed_bundle_round_trip_with_a_real_debian_package(self):
        fixture = self.root / "fixture"
        version = json.loads((ROOT / "package.json").read_text())["version"]
        manifest = self.bundle(fixture, version)
        output = self.root / "published"
        release.bundle(
            "v" + version,
            fixture / manifest["package"]["file"],
            output,
            self.private,
            self.key,
        )
        verified = updater.read_manifest(output, self.key)
        self.assertTrue(updater.verify_package(output, verified).exists())

    def test_mismatched_public_key_stops_publication(self):
        fixture = self.root / "fixture"
        version = json.loads((ROOT / "package.json").read_text())["version"]
        manifest = self.bundle(fixture, version)
        other_private = self.root / "other.pem"
        other_public = self.root / "other.pub"
        updater.run(
            ["openssl", "genpkey", "-algorithm", "ED25519", "-out", str(other_private)]
        )
        updater.run(
            [
                "openssl",
                "pkey",
                "-in",
                str(other_private),
                "-pubout",
                "-out",
                str(other_public),
            ]
        )
        with self.assertRaisesRegex(updater.UpdateError, "signature"):
            release.bundle(
                "v" + version,
                fixture / manifest["package"]["file"],
                self.root / "published",
                self.private,
                other_public,
            )

    def test_package_payload_is_checked_against_the_release_checkout(self):
        fixture = self.root / "fixture"
        version = json.loads((ROOT / "package.json").read_text())["version"]
        manifest = self.bundle(fixture, version)
        package = fixture / manifest["package"]["file"]
        release.verify_payload(package)
        with patch.object(Path, "read_bytes", return_value=b"different source"):
            with self.assertRaisesRegex(ValueError, "does not match"):
                release.verify_payload(package)

    def test_key_generation_refuses_to_replace_existing_keys(self):
        directory = self.root / "keys"
        release.keygen(directory)
        original = (directory / "update-public.pem").read_bytes()
        with self.assertRaisesRegex(ValueError, "existing"):
            release.keygen(directory)
        self.assertEqual((directory / "update-public.pem").read_bytes(), original)

    def test_archive_preserves_previous_versions_and_changes_latest_atomically(self):
        spec = importlib.util.spec_from_file_location(
            "archive_tools", ROOT / "scripts/release/archive.py"
        )
        tools = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(tools)
        first = self.root / "first"
        self.bundle(first, "0.1.0")
        second = self.root / "second"
        self.bundle(second, "0.1.1")
        folder = self.root / "served"
        tools.archive(first, folder, self.key, latest=True)
        tools.archive(second, folder, self.key, latest=True)
        self.assertEqual((folder / "latest").resolve(), folder / "v0.1.1")
        self.assertTrue((folder / "v0.1.0/update.sig").exists())
        self.assertEqual(tools.archive(first, folder, self.key), folder / "v0.1.0")
        (folder / "v0.1.0/update.sig").write_bytes(b"x" * 64)
        with self.assertRaisesRegex(ValueError, "different content"):
            tools.archive(first, folder, self.key)
