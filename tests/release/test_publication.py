import importlib.util
import io
import json
import os
import shutil
import subprocess
import sys
import types
from unittest.mock import patch
from pathlib import Path

sys.path[:0] = [str(Path(__file__).resolve().parents[1] / "updater")]
from fixtures import ROOT, ReleaseFixture, updater

sys.path.insert(0, str(ROOT / "scripts/release"))
import release


def module(name, filename):
    spec = importlib.util.spec_from_file_location(
        name, ROOT / "scripts/release" / filename
    )
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


spaces = module("spaces_publication", "publish-spaces.py")
github = module("github_publication", "publish-github.py")
PREFIX = "updater/sourccey-kiosk/"


class Missing(Exception):
    pass


class Storage:
    exceptions = types.SimpleNamespace(NoSuchKey=Missing)

    def __init__(self):
        self.objects = {"updater/latest.json": b"desktop is separate"}
        self.writes = []
        self.fail = set()
        self.corrupt = set()

    def get_object(self, **args):
        if args["Key"] not in self.objects:
            raise Missing
        return {"Body": io.BytesIO(self.objects[args["Key"]])}

    def put_object(self, **args):
        assert set(args) <= {
            "Bucket",
            "Key",
            "Body",
            "ACL",
            "ContentType",
            "CacheControl",
        }
        if args["Key"] in self.fail:
            raise OSError("simulated upload failure")
        body = args["Body"]
        data = body.read() if hasattr(body, "read") else body
        self.writes.append({**args, "Body": data})
        self.objects[args["Key"]] = b"corrupt" if args["Key"] in self.corrupt else data


class GitHub:
    def __init__(self):
        self.exists = False
        self.draft = True
        self.prerelease = False
        self.assets = {}
        self.calls = []
        self.tag = None

    def __call__(self, args):
        self.calls.append(args)
        result = subprocess.CompletedProcess(args, 0, "", "")
        if args[1] == "api":
            metadata = {
                "tag_name": self.tag,
                "draft": self.draft,
                "prerelease": self.prerelease,
                "assets": [{"name": name} for name in self.assets],
            }
            if "--slurp" in args:
                result.stdout = json.dumps([[metadata] if self.exists else []])
                return result
            if not self.exists or self.draft:
                return subprocess.CompletedProcess(args, 1, "", "Not Found (HTTP 404)")
            result.stdout = json.dumps(metadata)
        elif args[2] == "create":
            self.exists = True
            self.tag = args[3]
            self.prerelease = "--prerelease" in args
        elif args[2] == "upload":
            for path in args[args.index("--repo") + 2 : -1]:
                file = Path(path)
                self.assets[file.name] = file.read_bytes()
        elif args[2] == "download":
            folder = Path(args[args.index("--dir") + 1])
            for index, value in enumerate(args):
                if value == "--pattern" and args[index + 1] in self.assets:
                    name = args[index + 1]
                    (folder / name).write_bytes(self.assets[name])
        elif args[2] == "edit":
            self.draft = False
        return result


class Publication(ReleaseFixture):
    def public_bundle(self, version="0.1.1"):
        folder = self.root / version
        manifest = self.bundle(folder, version)
        shutil.copyfile(self.key, folder / "update-public.pem")
        (folder / "SHA256SUMS").write_text(release.checksums(folder, manifest))
        return folder

    def test_stage_uploads_all_five_assets_before_manifest_without_touching_latest(
        self,
    ):
        folder, client = self.public_bundle(), Storage()
        result = spaces.publish(client, folder, self.key, tag="v0.1.1")
        manifest = updater.read_manifest(folder, self.key)
        expected = release.asset_names(manifest)
        self.assertTrue(
            all(PREFIX + "v0.1.1/" + name in client.objects for name in expected)
        )
        uploaded = [w["Key"].split("/")[-1] for w in client.writes[:5]]
        self.assertCountEqual(uploaded, expected)
        self.assertEqual(uploaded[-1], "update.json")
        self.assertEqual(client.objects["updater/latest.json"], b"desktop is separate")
        self.assertNotIn(PREFIX + "latest.json", client.objects)
        self.assertFalse(result["is_latest"])
        self.assertTrue(all(w["Key"].startswith(PREFIX) for w in client.writes))
        self.assertTrue(
            all(w["CacheControl"].endswith("immutable") for w in client.writes[:5])
        )

    def test_stable_promotion_is_monotonic_and_identical_retries_write_nothing(self):
        old, newer, client = (
            self.public_bundle("0.1.0"),
            self.public_bundle("0.2.0"),
            Storage(),
        )
        result = spaces.publish(client, newer, self.key, latest=True)
        self.assertTrue(result["is_latest"])
        writes = len(client.writes)
        again = spaces.publish(client, newer, self.key, latest=True)
        self.assertEqual(again["latest_status"], "current")
        self.assertEqual(len(client.writes), writes)
        result = spaces.publish(client, old, self.key, latest=True)
        self.assertFalse(result["is_latest"])
        self.assertEqual(result["latest_status"], "newer_exists")
        self.assertEqual(
            client.objects[PREFIX + "latest.json"], (newer / "update.json").read_bytes()
        )
        self.assertTrue((PREFIX + "v0.1.0/update.json") in client.objects)

    def test_prereleases_have_version_folders_and_cannot_advance_stable_discovery(self):
        folder, client = self.public_bundle("0.2.0-rc.1"), Storage()
        spaces.publish(client, folder, self.key)
        self.assertIn(PREFIX + "v0.2.0-rc.1/update-public.pem", client.objects)
        self.assertNotIn(PREFIX + "latest.json", client.objects)
        writes = len(client.writes)
        with self.assertRaises(updater.UpdateError):
            spaces.publish(client, folder, self.key, latest=True)
        self.assertEqual(len(client.writes), writes)

    def test_stable_initialized_survives_prereleases_and_lost_manifest(self):
        client = Storage()
        rc = self.public_bundle("0.1.1-rc.1")
        spaces.publish(client, rc, self.key)

        def initialized():
            return json.loads(client.objects[PREFIX + "layout.json"])[
                "stable_initialized"
            ]

        self.assertIs(initialized(), False)
        spaces.publish(client, self.public_bundle("0.1.1"), self.key, latest=True)
        self.assertIs(initialized(), True)
        del client.objects[PREFIX + "latest.json"]
        spaces.publish(client, rc, self.key)
        self.assertIs(initialized(), True)

    def test_failed_package_upload_never_exposes_a_new_tag_manifest_or_latest(self):
        folder, client = self.public_bundle(), Storage()
        name = updater.read_manifest(folder, self.key)["package"]["file"]
        client.fail.add(PREFIX + "v0.1.1/" + name)
        with self.assertRaises(OSError):
            spaces.publish(client, folder, self.key, latest=True)
        self.assertNotIn(PREFIX + "v0.1.1/update.json", client.objects)
        self.assertNotIn(PREFIX + "latest.json", client.objects)
        client.fail.clear()
        self.assertTrue(
            spaces.publish(client, folder, self.key, latest=True)["is_latest"]
        )

    def test_corrupt_upload_never_promotes_latest(self):
        folder, client = self.public_bundle(), Storage()
        client.corrupt.add(PREFIX + "v0.1.1/update-public.pem")
        with self.assertRaisesRegex(ValueError, "verification failed"):
            spaces.publish(client, folder, self.key, latest=True)
        self.assertNotIn(PREFIX + "latest.json", client.objects)
        self.assertNotIn(PREFIX + "v0.1.1/update.json", client.objects)

    def test_interrupted_latest_pair_remains_installable_and_retry_recovers(self):
        old, newer, client = (
            self.public_bundle("0.1.0"),
            self.public_bundle("0.2.0"),
            Storage(),
        )
        spaces.publish(client, old, self.key, latest=True)
        client.fail.add(PREFIX + "latest.json")
        with self.assertRaises(OSError):
            spaces.publish(client, newer, self.key, latest=True)
        self.assertEqual(
            client.objects[PREFIX + "latest.json"], (old / "update.json").read_bytes()
        )
        self.assertEqual(
            client.objects[PREFIX + "latest.sig"], (newer / "update.sig").read_bytes()
        )
        folder = self.root / "reader"
        folder.mkdir()
        (folder / "update.json").write_bytes(client.objects[PREFIX + "latest.json"])
        url = updater.resolved_signature_url(folder, None, updater.DEFAULT_RELEASE_BASE)
        self.assertTrue(url.endswith("/v0.1.0/update.sig"))
        (folder / "update.sig").write_bytes(
            client.objects[PREFIX + "v0.1.0/update.sig"]
        )
        self.assertEqual(updater.read_manifest(folder, self.key)["version"], "0.1.0")
        # Exercise both real reader paths against the mismatched mutable pair.
        requested = []

        def download(url, target, limit):
            requested.append(url)
            assert url.startswith(updater.DEFAULT_RELEASE_BASE)
            name = PREFIX + url.removeprefix(updater.DEFAULT_RELEASE_BASE)
            value = client.objects[name]
            assert len(value) <= limit
            target.write_bytes(value)

        spec = importlib.util.spec_from_file_location(
            "setup_publication_reader", ROOT / "setup/setup.py"
        )
        setup = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(setup)
        bootstrap = self.root / "bootstrap"
        bootstrap.mkdir()
        setup.fetch(bootstrap, self.key, None, download)
        self.assertEqual(updater.read_manifest(bootstrap, self.key)["version"], "0.1.0")
        device = self.device()
        self.version = "0.0.0"
        device.downloader = download
        self.assertEqual(device.check(), "0.1.0")
        self.assertFalse(any(url.endswith("/latest.sig") for url in requested))
        client.fail.clear()
        self.assertTrue(
            spaces.publish(client, newer, self.key, latest=True)["is_latest"]
        )
        self.assertEqual(
            client.objects[PREFIX + "latest.json"], (newer / "update.json").read_bytes()
        )

    def test_existing_version_conflict_is_rejected_before_any_writes(self):
        folder, client = self.public_bundle(), Storage()
        spaces.publish(client, folder, self.key)
        client.objects[PREFIX + "v0.1.1/update.sig"] = b"changed"
        writes = len(client.writes)
        with self.assertRaisesRegex(ValueError, "different bytes"):
            spaces.publish(client, folder, self.key, latest=True)
        self.assertEqual(len(client.writes), writes)

    def test_no_private_or_unexpected_asset_can_be_published(self):
        folder, client = self.public_bundle(), Storage()
        (folder / "update-private.pem").write_text("not a real key")
        with self.assertRaisesRegex(ValueError, "exactly the five"):
            spaces.publish(client, folder, self.key)
        self.assertFalse(client.writes)

    def test_extra_material_in_public_pem_cannot_be_uploaded_even_with_new_checksums(
        self,
    ):
        folder, client = self.public_bundle(), Storage()
        public = folder / "update-public.pem"
        public.write_bytes(
            public.read_bytes()
            + b"\n-----BEGIN PRIVATE KEY-----\nnot-a-real-key\n-----END PRIVATE KEY-----\n"
        )
        manifest = updater.read_manifest(folder, self.key)
        (folder / "SHA256SUMS").write_text(release.checksums(folder, manifest))
        with self.assertRaisesRegex(ValueError, "only the public PEM"):
            spaces.publish(client, folder, self.key)
        self.assertFalse(client.writes)

    def test_bad_checksum_or_tag_stops_before_upload(self):
        folder, client = self.public_bundle(), Storage()
        with self.assertRaisesRegex(ValueError, "publishing tag"):
            spaces.publish(client, folder, self.key, tag="v0.2.0")
        (folder / "SHA256SUMS").write_text("incorrect")
        with self.assertRaisesRegex(ValueError, "checksums"):
            spaces.publish(client, folder, self.key)
        self.assertFalse(client.writes)

    def test_invalid_discovery_version_cannot_select_an_external_signature_url(self):
        folder = self.root / "download"
        folder.mkdir()
        for version in [
            "../escape",
            "https://example.invalid/token",
            "0.2.0-rc.1",
            123,
            {},
        ]:
            (folder / "update.json").write_text(json.dumps({"version": version}))
            with self.assertRaises(updater.UpdateError):
                updater.resolved_signature_url(
                    folder, None, updater.DEFAULT_RELEASE_BASE
                )

    def test_dry_run_verifies_and_prints_plan_without_credentials_or_boto3(self):
        folder = self.public_bundle()
        environment = {
            key: value
            for key, value in os.environ.items()
            if not key.startswith("SPACES_")
        }
        result = subprocess.run(
            [
                sys.executable,
                str(ROOT / "scripts/release/publish-spaces.py"),
                "--bundle",
                str(folder),
                "--public-key",
                str(self.key),
                "--tag",
                "v0.1.1",
                "--latest",
                "--dry-run",
            ],
            env=environment,
            capture_output=True,
            text=True,
            check=True,
        )
        plan = json.loads(result.stdout)
        self.assertEqual(plan["tag"], "v0.1.1")
        self.assertEqual(len(plan["objects"]), 5)
        self.assertTrue(plan["promote_stable"])

    def test_github_draft_is_verified_before_publishing_and_retry_never_uploads(self):
        folder, client = self.public_bundle(), GitHub()
        result = github.mirror(folder, self.key, "v0.1.1", runner=client)
        self.assertEqual(result["state"], "published")
        self.assertFalse(client.draft)
        original = dict(client.assets)
        client.calls.clear()
        result = github.mirror(folder, self.key, "v0.1.1", runner=client)
        self.assertEqual(result["state"], "existing_verified")
        self.assertEqual(client.assets, original)
        self.assertFalse(
            any("upload" in call or "edit" in call for call in client.calls)
        )

    def test_only_empty_rc_draft_can_be_prepared_early(self):
        client = GitHub()
        with self.assertRaises(ValueError):
            github.prepare_rc("v0.1.1", runner=client)
        self.assertFalse(client.calls)
        for _ in range(2):
            github.prepare_rc("v0.1.1-rc.1", runner=client)
        self.assertTrue(client.draft and client.prerelease)
        self.assertFalse(client.assets)
        self.assertEqual(sum("create" in call for call in client.calls), 1)
        self.assertFalse(any("upload" in call or "edit" in call for call in client.calls))

    def test_prepared_rc_matches_exact_asset_ids_and_never_edits(self):
        tag = "v0.2.0-rc.1"
        folder = self.public_bundle(tag[1:])
        draft = {"id": 42, "draft": True, "prerelease": True, "tag_name": tag, "assets": []}

        def read(args):
            self.assertEqual(args, ["gh", "api", f"repos/{github.REPO}/releases/42"])
            return subprocess.CompletedProcess(args, 0, json.dumps(draft), "")

        def upload(rid, path):
            self.assertEqual(rid, 42)
            asset_id = sorted(folder.iterdir()).index(path) + 1
            draft["assets"].append({"name": path.name, "id": asset_id})
            return asset_id

        def stage():
            return github.stage_prepared(folder, self.key, tag, 42, runner=read, transfer=upload)

        self.assertEqual(stage(), {"state": "draft_verified", "id": 42})
        self.assertEqual(len(draft["assets"]), 5)
        with self.assertRaisesRegex(ValueError, "empty draft"):
            stage()
        draft.update(draft=False, assets=[])
        with self.assertRaisesRegex(ValueError, "draft changed"):
            stage()
        draft.update(draft=True, tag_name="another-tag")
        with self.assertRaisesRegex(ValueError, "draft changed"):
            stage()
        self.assertFalse(draft["assets"])

    def test_upload_requires_matching_readback(self):
        path = self.public_bundle() / "update.json"
        with patch.dict(os.environ, GH_TOKEN="fixture"), patch.object(
            github.http.client, "HTTPSConnection"
        ) as connect, patch.object(github.subprocess, "run") as download:
            response = connect.return_value.getresponse.return_value
            response.status = 201
            response.read.return_value = b'{"name":"update.json","state":"uploaded","id":108}'
            download.side_effect = lambda *a, **kw: kw["stdout"].write(b"wrong bytes")
            with self.assertRaisesRegex(ValueError, "asset verification"):
                github.upload_verified(42, path)
            download.side_effect = lambda *a, **kw: kw["stdout"].write(path.read_bytes())
            self.assertEqual(github.upload_verified(42, path), 108)
            self.assertIn("releases/assets/108", download.call_args.args[0][2])
            response.status = 422
            with self.assertRaisesRegex(ValueError, "HTTP 422"):
                github.upload_verified(42, path)

    def test_concurrent_staging_verifies_but_never_opens_the_draft(self):
        folder, client = self.public_bundle("0.2.0-rc.1"), GitHub()
        result = github.mirror(folder, self.key, "v0.2.0-rc.1", runner=client, stage_only=True)
        self.assertEqual(result["state"], "draft_verified")
        self.assertTrue(client.draft)
        self.assertTrue(client.prerelease)
        self.assertTrue(any("download" in call for call in client.calls))
        self.assertFalse(any("edit" in call for call in client.calls))
        client.draft = False
        client.calls.clear()
        result = github.mirror(folder, self.key, "v0.2.0-rc.1", runner=client, stage_only=True)
        self.assertEqual(result["state"], "existing_verified")
        self.assertFalse(any("upload" in call or "edit" in call for call in client.calls))

    def test_published_github_asset_conflicts_cannot_be_overwritten(self):
        folder, client = self.public_bundle(), GitHub()
        github.mirror(folder, self.key, "v0.1.1", runner=client)
        client.assets["update.json"] = b"tampered"
        client.calls.clear()
        with self.assertRaisesRegex(ValueError, "asset verification"):
            github.mirror(folder, self.key, "v0.1.1", runner=client)
        self.assertFalse(any("upload" in call for call in client.calls))

    def test_new_draft_visibility_delay_does_not_create_another_release(self):
        folder, client, pauses = self.public_bundle(), GitHub(), []
        hidden_reads = 0

        def delayed(args):
            nonlocal hidden_reads
            result = client(args)
            if "--slurp" in args and client.exists and hidden_reads < 2:
                hidden_reads += 1
                result.stdout = "[[]]"
            return result

        result = github.mirror(
            folder, self.key, "v0.1.1", runner=delayed, pause=pauses.append
        )
        self.assertEqual(result["state"], "published")
        self.assertEqual(len(pauses), 2)
        self.assertEqual(sum("create" in call for call in client.calls), 1)
        self.assertFalse(client.draft)

    def test_missing_new_draft_is_bounded_and_keeps_assets_unpublished(self):
        folder, client, pauses = self.public_bundle(), GitHub(), []

        def invisible(args):
            result = client(args)
            if "--slurp" in args:
                result.stdout = "[[]]"
            return result

        with self.assertRaisesRegex(ValueError, "created but is not visible"):
            github.mirror(
                folder, self.key, "v0.1.1", runner=invisible, pause=pauses.append
            )
        self.assertLessEqual(sum(pauses), 15)
        self.assertTrue(pauses)
        self.assertEqual(sum("create" in call for call in client.calls), 1)
        self.assertFalse(
            any("upload" in call or "edit" in call for call in client.calls)
        )
        self.assertTrue(client.draft)
        self.assertEqual(client.assets, {})

    def test_existing_draft_is_found_on_a_later_release_page_without_recreation(self):
        folder, client = self.public_bundle(), GitHub()
        client.exists, client.tag = True, "v0.1.1"

        def paginated(args):
            result = client(args)
            if "--slurp" in args:
                result.stdout = json.dumps(
                    [[{"tag_name": "v9.0.0"}], *json.loads(result.stdout)]
                )
            return result

        github.mirror(folder, self.key, "v0.1.1", runner=paginated)
        self.assertFalse(any("create" in call for call in client.calls))
        self.assertFalse(client.draft)

    def test_github_rejects_unexpected_assets_and_marks_rc_as_prerelease(self):
        folder, client = self.public_bundle("0.2.0-rc.1"), GitHub()
        github.mirror(folder, self.key, "v0.2.0-rc.1", runner=client)
        self.assertTrue(client.prerelease)
        client.assets["unapproved.txt"] = b"unexpected"
        with self.assertRaisesRegex(ValueError, "unexpected assets"):
            github.mirror(folder, self.key, "v0.2.0-rc.1", runner=client)

    def test_published_github_missing_asset_is_not_silently_repaired(self):
        folder, client = self.public_bundle(), GitHub()
        github.mirror(folder, self.key, "v0.1.1", runner=client)
        del client.assets["update.sig"]
        client.calls.clear()
        with self.assertRaisesRegex(ValueError, "incomplete"):
            github.mirror(folder, self.key, "v0.1.1", runner=client)
        self.assertFalse(any("upload" in call for call in client.calls))

    def test_archive_preserves_complete_public_bundles(self):
        archive = module("complete_archive", "archive.py")
        folder = self.public_bundle()
        target = archive.archive(folder, self.root / "archive", self.key, latest=True)
        self.assertEqual(
            {p.name for p in target.iterdir()}, {p.name for p in folder.iterdir()}
        )
        self.assertEqual(
            (target / "SHA256SUMS").read_bytes(), (folder / "SHA256SUMS").read_bytes()
        )

    def test_signed_bundle_records_source_and_runtime_pins(self):
        version = release.current_version()
        folder = self.public_bundle(version)
        manifest = updater.read_manifest(folder, self.key, stable=False)
        output = self.root / "signed"
        release.bundle(
            "v" + version,
            folder / manifest["package"]["file"],
            output,
            self.private,
            self.key,
            source_commit="a" * 40,
        )
        verified = release.verify_bundle(output, self.key, tag="v" + version)
        self.assertEqual(verified["source"]["commit"], "a" * 40)
        self.assertEqual(
            verified["source"]["runtime"],
            json.loads((ROOT / "deploy/robot/runtime.json").read_text()),
        )
        self.assertEqual(
            {p.name for p in output.iterdir()}, set(release.asset_names(verified))
        )
