import io
import json
import os
import shutil
import sys
import time
from unittest.mock import patch

from fixtures import ROOT, ReleaseFixture, updater

sys.path[:0] = [str(ROOT), str(ROOT / "deploy/robot")]
import manager
import provision
import runtime_setup
import station
from worker import Hold

import setup


class Kiosk(ReleaseFixture):
    def test_existing_user_uv_needs_no_download(self):
        binary = self.root / ".local/bin/uv"
        binary.parent.mkdir(parents=True)
        binary.write_text("#!/bin/sh\necho 'uv 0.9.1'\n")
        binary.chmod(0o755)
        with (
            patch.object(shutil, "which", return_value=None),
            patch.object(
                runtime_setup.urllib.request, "urlopen", side_effect=AssertionError
            ),
        ):
            self.assertEqual(runtime_setup.find_uv(self.root), binary)

    def test_invalid_uv_download_never_replaces_existing_binary(self):
        binary = self.root / "uv"
        binary.write_bytes(b"original")
        with patch.object(
            runtime_setup.urllib.request, "urlopen", return_value=io.BytesIO(b"corrupt")
        ):
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                runtime_setup.bootstrap_uv(binary)
        self.assertEqual(binary.read_bytes(), b"original")

    def test_exact_tag_and_wrong_signed_version(self):
        source = self.root / "release"
        self.bundle(source)

        def download(url, path, limit):
            shutil.copyfile(source / url.split("/")[-1], path)

        dest = self.root / "download"
        dest.mkdir()
        setup.fetch(dest, self.key, "v0.1.1", download)
        with self.assertRaisesRegex(ValueError, "differs"):
            setup.fetch(dest, self.key, "v0.1.2", download)
        with self.assertRaises(updater.UpdateError):
            setup.fetch(dest, self.key, "v../latest", download)

    def test_release_and_expiry_latch(self):
        hold = Hold()
        hold.accept(["w", 1.2, 1, 0, False], 1)
        self.assertFalse(hold.current(1))
        hold.accept(["w", 1.3, 1, 0, True], 1)
        self.assertEqual(hold.current(1.2), "w")
        hold.accept(["w", 1.65, 1, 0, False], 1.4)
        self.assertFalse(hold.current(1.4))
        hold.accept(["s", 1.7, 2, 0, True], 1.5)
        self.assertEqual(hold.current(1.5), "s")
        hold.accept(["", 1.8, 2, 0, False], 1.6)
        hold.accept(["s", 1.9, 2, 0, False], 1.7)
        self.assertFalse(hold.current(1.7))

    def test_real_child_exclusion_stale_status_and_stop(self):
        lock = self.root / "lock"
        lock.touch()
        host = manager.Supervisor()
        with (
            patch.object(manager, "LOCK", lock),
            patch.object(manager, "RUN", self.root),
            patch.dict(manager.JOBS, local=["-c", "import time;time.sleep(10)"]),
            patch.dict(os.environ, KIOSK_PYTHON=sys.executable),
        ):
            old = host.epoch
            host.handle({"op": "stop"})
            with self.assertRaises(ValueError):
                host.handle(dict(op="local", confirmed=True, epoch=old))
            with updater.motion_lock(lock), self.assertRaises(BlockingIOError):
                host.start("local")
            token = host.handle(dict(op="local", confirmed=True, epoch=host.epoch))[
                "session"
            ]
            try:
                with self.assertRaises(ValueError):
                    host.start("full")
                with self.assertRaises(updater.UpdateError), updater.motion_lock(lock):
                    pass
                sample = self.root / "sample"
                sample.write_text(
                    json.dumps(dict(pid=host.process.pid, at=time.monotonic() - 4))
                )
                self.assertFalse(host.status()["sample"])
                sample.write_text(
                    json.dumps(dict(pid=host.process.pid, at=time.monotonic()))
                )
                drive = dict(
                    op="drive",
                    session=token,
                    seq=1,
                    key="w",
                    time=time.time() * 1000,
                    press=1,
                    speed=0,
                )
                host.handle(drive)
                with self.assertRaises(ValueError):
                    host.handle(drive)
                with self.assertRaises(ValueError):
                    host.handle(dict(drive, seq=2, session="old"))
            finally:
                host.handle({"op": "stop"})
                host.process.wait(timeout=3)
                self.assertEqual(host.status()["mode"], "idle")
            with updater.motion_lock(lock):
                pass

    def test_pair_claim_preserves_identity_and_hides_secret(self):
        with (
            patch.object(station, "CACHE", self.root),
            patch.object(station, "SETTINGS", self.root),
            patch.object(
                station,
                "request",
                side_effect=[
                    dict(status="pending", session_id="session", pairing_code="123"),
                    dict(
                        status="claimed",
                        owned_robot_id="robot",
                        device_auth_token="private-value",
                    ),
                ],
            ) as http,
        ):
            self.assertEqual(station.pairing(True)["code"], "123")
            device = http.call_args.args[1]["device_id"]
            result = station.pairing(True)
            self.assertEqual(result["status"], "claimed")
            self.assertNotIn("private-value", json.dumps(result))
            path = station.credentials()
            self.assertEqual(json.loads(path.read_text())["device_id"], device)
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(station.pairing(False), result)
            self.assertEqual(http.call_count, 2)

    def test_lightdm_preserves_other_seats(self):
        text = (
            "[Seat:*]\nuser-session=old\nfoo=keep\n[Seat:seat1]\nuser-session=other\n"
        )
        changed = provision.session_override(text)
        self.assertNotIn("\nuser-session=old", changed)
        self.assertIn("foo=keep", changed)
        self.assertIn("\nuser-session=other", changed)
        self.assertEqual(provision.session_override(changed), changed)

    def test_wifi_escaped_names(self):
        self.assertEqual(
            station.rows(r"Lab\:West:74:WPA2"), [["Lab:West", "74", "WPA2"]]
        )
