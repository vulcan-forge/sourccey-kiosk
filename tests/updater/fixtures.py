import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "deploy"))
import updater


class ReleaseFixture(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        # Package verification compares each member to its build input. Keep
        # a private inert replacement for the generated ARM executable so
        # Debian tests require neither a second architecture nor a Rust build.
        native = self.root / "sourccey-host"
        native.write_bytes(b"inert host fixture")
        native.chmod(0o755)
        config = ROOT / "src-tauri/tauri.conf.json"
        read_text = Path.read_text

        def fixture_config(path, *args, **kwargs):
            raw = read_text(path, *args, **kwargs)
            if path == config:
                conf = json.loads(raw)
                files = conf["bundle"]["linux"]["deb"]["files"]
                host = "/usr/lib/sourccey-kiosk/provision/robot/sourccey-host"
                self.assertEqual(files[host], "../robot/target/release/sourccey-host")
                files[host] = str(native)
                return json.dumps(conf)
            return raw

        self.enterContext(patch.object(Path, "read_text", fixture_config))
        # Never contend with the live service when running the suite on a Pi.
        lock = self.root / "motion.lock"
        lock.touch()
        motion_lock = updater.motion_lock
        self.enterContext(
            patch.object(updater, "motion_lock", lambda path=lock: motion_lock(path))
        )
        self.private = self.root / "private.pem"
        self.key = self.root / "public.pem"
        updater.run(
            ["openssl", "genpkey", "-algorithm", "ED25519", "-out", str(self.private)]
        )
        updater.run(
            [
                "openssl",
                "pkey",
                "-in",
                str(self.private),
                "-pubout",
                "-out",
                str(self.key),
            ]
        )

    def sign(self, folder):
        updater.run(
            [
                "openssl",
                "pkeyutl",
                "-sign",
                "-inkey",
                str(self.private),
                "-rawin",
                "-in",
                str(folder / "update.json"),
                "-out",
                str(folder / "update.sig"),
            ]
        )

    def bundle(
        self,
        folder,
        version="0.1.1",
        *,
        architecture="arm64",
        package_name=updater.PACKAGE,
    ):
        folder.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=self.root) as temporary:
            source = Path(temporary)
            (source / "DEBIAN").mkdir()
            (source / "DEBIAN/control").write_text(
                f"Package: {package_name}\nVersion: {version}\nArchitecture: {architecture}\n"
                "Maintainer: Test <test@example.invalid>\nDescription: Inert package fixture\n"
            )
            config = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text())
            for destination, original in config["bundle"]["linux"]["deb"][
                "files"
            ].items():
                target = source / destination.lstrip("/")
                target.parent.mkdir(parents=True, exist_ok=True)
                # The native host, like the kiosk binary below, is generated
                # only by ARM64 builds. Keep package tests inert on clean clones.
                if original == "../robot/target/release/sourccey-host":
                    target.write_text("inert native host fixture, never executed\n")
                    target.chmod(0o755)
                    continue
                shutil.copyfile(ROOT / "src-tauri" / original, target)
                target.chmod(
                    0o755
                    if (ROOT / "src-tauri" / original).stat().st_mode & 0o111
                    else 0o644
                )
            binary = source / "usr/bin/sourccey-kiosk"
            binary.parent.mkdir(parents=True, exist_ok=True)
            binary.write_text("inert fixture; never executed\n")
            binary.chmod(0o755)
            name = f"sourccey-kiosk_{version}_arm64.deb"
            package = folder / name
            updater.run(
                ["dpkg-deb", "--build", "--root-owner-group", str(source), str(package)]
            )
        manifest = {
            "schema": 1,
            "version": version,
            "repository": updater.REPOSITORY,
            "platform": "linux-arm64",
            "package": {
                "file": name,
                "url": f"https://github.com/{updater.REPOSITORY}/releases/download/v{version}/{name}",
                "deb_version": version,
                "sha256": hashlib.sha256(package.read_bytes()).hexdigest(),
                "size": package.stat().st_size,
            },
        }
        (folder / "update.json").write_text(json.dumps(manifest))
        self.sign(folder)
        return manifest

    def device(self):
        state = self.root / "state"
        public = self.root / "public"
        proc = self.root / "proc"
        proc.mkdir()
        os_release = self.root / "os-release"
        os_release.write_text("ID=debian\nVERSION_CODENAME=bookworm\n")
        self.version = "0.1.0"
        self.commands = []

        def runner(args, **kwargs):
            self.commands.append(args)
            if args[:2] == ["dpkg", "--print-architecture"]:
                return subprocess.CompletedProcess(args, 0, "arm64\n", "")
            if args[0] == "dpkg-query":
                return subprocess.CompletedProcess(args, 0, self.version, "")
            if args[0] == "apt-get":
                self.version = updater.run(
                    ["dpkg-deb", "--field", args[-1], "Version"]
                ).stdout.strip()
                return subprocess.CompletedProcess(args, 0, "", "")
            return updater.run(args, **kwargs)

        device = updater.Updater(
            state=state,
            public=public,
            config=self.root / "config.json",
            key=self.key,
            runner=runner,
            proc=proc,
            os_release=os_release,
        )
        return device
