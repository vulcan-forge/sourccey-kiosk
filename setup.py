#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Pi installation. Build as the login user, elevate only for system configuration."""

import argparse
import json
import os
import pwd
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
sys.path[:0] = [str(ROOT / "deploy"), str(ROOT / "scripts/release")]
import updater


def fetch(folder, key, tag, download=updater.download):
    if tag is not None:
        if not tag.startswith("v"):
            raise ValueError("Expected vX.Y.Z")
        updater.version_tuple(tag[1:], stable=False)
    base = (
        f"https://github.com/{updater.REPOSITORY}/releases/download/{tag}/"
        if tag
        else updater.LATEST
    )
    for name, limit in (("update.json", 65536), ("update.sig", 64)):
        download(base + name, folder / name, limit)
    manifest = updater.read_manifest(folder, key, stable=tag is None)
    if tag and "v" + manifest["version"] != tag:
        raise ValueError("Signed version differs from requested tag")
    package = manifest["package"]
    download(package["url"], folder / package["file"], package["size"])
    updater.verify_package(folder, manifest)


def build(folder):
    import release

    if os.geteuid() == 0:
        raise ValueError("Run the source build as your regular account.")
    tag = "v" + json.loads((ROOT / "package.json").read_text())["version"]
    release.validate(tag)
    subprocess.run(["sudo", "apt-get", "update"], check=True)
    subprocess.run(
        [
            "sudo",
            "apt-get",
            "install",
            "-y",
            "build-essential",
            "pkg-config",
            "libwebkit2gtk-4.1-dev",
            "libssl-dev",
            "librsvg2-dev",
            "patchelf",
        ],
        check=True,
    )
    subprocess.run(["bun", "install", "--frozen-lockfile"], check=True, cwd=ROOT)
    subprocess.run(["bun", "run", "tauri:build:kiosk"], check=True, cwd=ROOT)
    packages = list(
        (ROOT / "src-tauri/target/release/bundle/deb").glob(f"*_{tag[1:]}_arm64.deb")
    )
    if len(packages) != 1:
        raise ValueError("Expected one matching ARM64 Debian package")
    keys = ROOT / ".local/development"
    if not keys.exists():
        release.keygen(keys)
    key = keys / "update-public.pem"
    release.bundle(tag, packages[0], folder, keys / "update-private.pem", key)
    return key


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument(
        "--build",
        action="store_true",
        help="Build this checkout on an ARM64 development Pi",
    )
    source.add_argument("--tag", help="Exact release, defaults to the checked-out tag")
    source.add_argument("--latest-stable", action="store_true")
    source.add_argument("--bundle", type=Path, help="Local signed release directory")
    parser.add_argument(
        "--public-key", type=Path, default=Path("/etc/sourccey-kiosk/update-public.pem")
    )
    parser.add_argument(
        "--kiosk-user",
        default=os.environ.get("SUDO_USER") or pwd.getpwuid(os.getuid()).pw_name,
    )
    parser.add_argument(
        "--ui-only", action="store_true", help="Skip robot runtime provisioning"
    )
    parser.add_argument(
        "--offline",
        action="store_true",
        help="Use a local bundle and cached OS packages, keeping the existing runtime",
    )
    args = parser.parse_args()
    if args.offline:
        if not args.bundle:
            parser.error("--offline requires --bundle")
        args.ui_only = True
    updater.Updater().platform_check()
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        key = args.public_key.resolve()
        if args.build:
            key = build(folder)
        else:
            if not key.is_file():
                parser.error(
                    "Supply the independently trusted release key with --public-key"
                )
            if args.bundle:
                folder = args.bundle.resolve()
            else:
                tag = args.tag
                if not tag and not args.latest_stable:
                    tags = subprocess.check_output(
                        ["git", "tag", "--points-at", "HEAD", "--list", "v*"],
                        cwd=ROOT,
                        text=True,
                    ).splitlines()
                    if len(tags) != 1:
                        parser.error(
                            "Select --tag vX.Y.Z, --latest-stable, --bundle or --build"
                        )
                    tag = tags[0]
                fetch(folder, key, tag)
        subprocess.run(
            [
                "sudo",
                "/usr/bin/python3",
                ROOT / "deploy/provision.py",
                folder,
                "--public-key",
                key,
                "--kiosk-user",
                args.kiosk_user,
                *([] if args.ui_only else ["--runtime"]),
                *(["--offline"] if args.offline else []),
                *(["--development"] if args.build else []),
            ],
            check=True,
        )


if __name__ == "__main__":
    try:
        main()
    except (
        ValueError,
        OSError,
        updater.UpdateError,
        subprocess.CalledProcessError,
    ) as exc:
        sys.exit(str(exc))
