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
        version = release.current_version()
        self.assertEqual(release.validate("v" + version), version)

    def test_discovery_stamp_tracks_the_release(self):
        root = self.root / "stamp"
        (root / "deploy").mkdir(parents=True)
        (root / "kiosk").mkdir()
        for name in ["Cargo.toml", "Cargo.lock"]:
            (root / "kiosk" / name).write_bytes((release.ROOT / "kiosk" / name).read_bytes())
        (root / "deploy/firmware-version").write_text("stale")
        with self.assertRaisesRegex(ValueError, "Discovery firmware"):
            release.validate("v" + release.current_version(), root)

    def test_mismatched_tag_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "same version"):
            release.validate("v999.0.0")

    def test_signed_bundle_round_trip_with_a_real_debian_package(self):
        fixture = self.root / "fixture"
        version = release.current_version()
        manifest = self.bundle(fixture, version)
        output = self.root / "published"
        release.bundle(
            "v" + version,
            fixture / manifest["package"]["file"],
            output,
            self.private,
            self.key,
        )
        verified = updater.read_manifest(output, self.key, stable=False)
        self.assertTrue(updater.verify_package(output, verified).exists())

    def test_mismatched_public_key_stops_publication(self):
        fixture = self.root / "fixture"
        version = release.current_version()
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

    def test_debian_prerelease_precedes_stable_and_preserves_package_payload(self):
        fixture = self.root / "fixture"
        manifest = self.bundle(fixture, "0.1.0-rc.1")
        source = fixture / manifest["package"]["file"]
        original = source.read_bytes()
        destination = self.root / "normalized.deb"
        version = release.copy_release_package(source, destination, "0.1.0-rc.1")
        self.assertEqual(version, "0.1.0~rc.1")
        actual = updater.run(
            ["dpkg-deb", "--field", str(destination), "Version"]
        ).stdout.strip()
        self.assertEqual(actual, version)
        updater.run(["dpkg", "--compare-versions", actual, "lt", "0.1.0"])
        self.assertEqual(source.read_bytes(), original)
        release.verify_payload(destination)
        repeated = self.root / "normalized-again.deb"
        release.copy_release_package(destination, repeated, "0.1.0-rc.1")
        self.assertEqual(repeated.read_bytes(), destination.read_bytes())

    def test_debian_stable_package_is_preserved_and_wrong_version_is_rejected(self):
        fixture = self.root / "fixture"
        manifest = self.bundle(fixture, "0.1.0")
        source = fixture / manifest["package"]["file"]
        destination = self.root / "stable.deb"
        self.assertEqual(
            release.copy_release_package(source, destination, "0.1.0"), "0.1.0"
        )
        self.assertEqual(source.read_bytes(), destination.read_bytes())
        with self.assertRaisesRegex(ValueError, "differs"):
            release.copy_release_package(source, self.root / "wrong.deb", "0.1.1")

    def test_package_payload_is_checked_against_the_release_checkout(self):
        fixture = self.root / "fixture"
        version = release.current_version()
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

    def test_spaces_publisher_only_writes_kiosk_prefix_and_retains_old_builds(self):
        import io
        import types

        spec = importlib.util.spec_from_file_location(
            "spaces_publisher", ROOT / "scripts/release/publish-spaces.py"
        )
        tools = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(tools)

        class Missing(Exception):
            pass

        class Storage:
            exceptions = types.SimpleNamespace(NoSuchKey=Missing)

            def __init__(self):
                self.objects = {"updater/latest.json": b"desktop manifest"}
                self.writes = []

            def get_object(self, **args):
                if args["Key"] not in self.objects:
                    raise Missing()
                return {"Body": io.BytesIO(self.objects[args["Key"]])}

            def put_object(self, **args):
                self.writes.append(args)
                body = args["Body"]
                self.objects[args["Key"]] = (
                    body.read() if hasattr(body, "read") else body
                )

        client = Storage()
        first = self.root / "first"
        self.bundle(first, "0.1.0")
        second = self.root / "second"
        self.bundle(second, "0.1.1")
        import shutil

        for folder in (first, second):
            shutil.copyfile(self.key, folder / "update-public.pem")
            manifest = updater.read_manifest(folder, self.key)
            (folder / "SHA256SUMS").write_text(release.checksums(folder, manifest))
        tools.publish(client, first, self.key, True)
        tools.publish(client, second, self.key, True)
        self.assertEqual(client.objects["updater/latest.json"], b"desktop manifest")
        self.assertTrue(
            all(w["Key"].startswith("updater/sourccey-kiosk/") for w in client.writes)
        )
        self.assertIn("updater/sourccey-kiosk/v0.1.0/update.json", client.objects)
        self.assertEqual(
            client.objects["updater/sourccey-kiosk/latest.json"],
            (second / "update.json").read_bytes(),
        )
        tools.publish(client, first, self.key, True)
        self.assertEqual(
            client.objects["updater/sourccey-kiosk/latest.json"],
            (second / "update.json").read_bytes(),
        )
        client.objects["updater/sourccey-kiosk/v0.1.0/update.json"] = b"changed"
        before = len(client.writes)
        with self.assertRaisesRegex(ValueError, "different bytes"):
            tools.publish(client, first, self.key, True)
        self.assertEqual(len(client.writes), before)

    def test_default_release_source_has_its_own_latest_manifest(self):
        self.assertEqual(
            updater.manifest_urls(None, updater.DEFAULT_RELEASE_BASE),
            (
                "https://sourccey.nyc3.digitaloceanspaces.com/updater/sourccey-kiosk/latest.json",
                "https://sourccey.nyc3.digitaloceanspaces.com/updater/sourccey-kiosk/latest.sig",
            ),
        )
        self.assertIn(
            "updater/sourccey-kiosk/",
            updater.release_prefix("v0.1.0", updater.DEFAULT_RELEASE_BASE),
        )

    def test_release_configuration_preserves_existing_credentials(self):
        import subprocess

        spec = importlib.util.spec_from_file_location(
            "configure_tools", ROOT / "scripts/release/configure.py"
        )
        tools = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(tools)
        calls = []

        def run(args, **kwargs):
            calls.append(args)
            result = "[]"
            if "secret" in args and "list" in args:
                result = json.dumps([{"name": name} for name in tools.REQUIRED])
            if "variable" in args and "list" in args:
                result = json.dumps([{"name": "KIOSK_UPDATE_PUBLIC_KEY"}])
            return subprocess.CompletedProcess(args, 0, result, "")

        with patch.object(tools, "run", side_effect=run):
            self.assertTrue(tools.configure(write=True))
        self.assertFalse(any("create" in args or "set" in args for args in calls))

    def test_failed_spaces_secret_upload_revokes_new_key(self):
        import subprocess

        spec = importlib.util.spec_from_file_location(
            "configure_tools", ROOT / "scripts/release/configure.py"
        )
        tools = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(tools)
        calls = []

        def run(args, **kwargs):
            calls.append(args)
            result = "[]"
            if "secret" in args and "list" in args:
                result = json.dumps([{"name": "KIOSK_UPDATE_PRIVATE_KEY"}])
            if "variable" in args and "list" in args:
                result = json.dumps([{"name": "KIOSK_UPDATE_PUBLIC_KEY"}])
            if "create" in args:
                result = json.dumps(
                    [{"access_key": "fixture-id", "secret_key": "fixture-secret"}]
                )
            if "set" in args and "SPACES_SECRET_ACCESS_KEY" in args:
                raise subprocess.CalledProcessError(1, args)
            return subprocess.CompletedProcess(args, 0, result, "")

        with (
            patch.object(tools, "run", side_effect=run),
            patch.object(tools.subprocess, "run"),
        ):
            with self.assertRaises(subprocess.CalledProcessError):
                tools.configure(write=True)
        self.assertTrue(
            any("delete" in args and "fixture-id" in args for args in calls)
        )
