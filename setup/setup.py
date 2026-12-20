#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Install a signed kiosk release on a Pi. Use --build for a development build."""

import argparse
import json
import os
import pwd
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "deploy"), str(ROOT / "scripts/release")]
import updater
from progress import Progress


def fetch(folder, key, tag, download=updater.download, *, base=None, progress=None):
    base = base or updater.DEFAULT_RELEASE_BASE
    if not updater.fetch_manifest(download, folder, tag, base):
        raise ValueError(
            "No stable release is available yet. Use --tag with a published release candidate."
        )
    signature_url = updater.resolved_signature_url(folder, tag, base)
    download(signature_url, folder / "update.sig", 64)
    manifest = updater.read_manifest(folder, key, stable=tag is None)
    if tag and "v" + manifest["version"] != tag:
        raise ValueError("Signed version differs from requested tag")
    package = manifest["package"]
    package_url = (
        updater.release_prefix("v" + manifest["version"], base) + package["file"]
        if base
        else package["url"]
    )
    if progress:
        progress.set(
            "downloading",
            "Downloading the signed kiosk package.",
            version=manifest["version"],
            completed_bytes=0,
            total_bytes=package["size"],
        )
    if progress and download is updater.download:
        download(
            package_url,
            folder / package["file"],
            package["size"],
            progress=lambda count: progress.set(
                "downloading",
                "Downloading the signed kiosk package.",
                completed_bytes=count,
                total_bytes=package["size"],
            ),
        )
    else:
        download(package_url, folder / package["file"], package["size"])
    if progress:
        progress.set("verifying", "Verifying the package signature and checksum.")
    updater.verify_package(folder, manifest)


def build(folder, progress=None):
    import release

    if os.geteuid() == 0:
        raise ValueError("Run the source build as your regular account.")
    for command in ("bun", "cargo", "rustc", "sudo"):
        if not shutil.which(command):
            raise ValueError(
                f"Source builds require {command} on PATH. Use --tag to install a prebuilt release."
            )
    key = ROOT / ".local/development/update-public.pem"
    trusted = Path("/etc/sourccey-kiosk/update-public.pem")
    if trusted.exists() and (
        not key.exists() or trusted.read_bytes() != key.read_bytes()
    ):
        raise ValueError(
            "This Pi trusts a different signing key. Build on a development image or explicitly migrate trust first."
        )
    tag = "v" + json.loads((ROOT / "package.json").read_text())["version"]
    release.validate(tag)
    if progress:
        progress.set(
            "preparing",
            "Preparing the source build and system dependencies.",
            version=tag[1:],
        )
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
    if progress:
        progress.set(
            "building",
            "Building the kiosk app from source. Compiler output remains in the terminal.",
        )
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
    if progress:
        progress.set("verifying", "Verifying and signing the built kiosk package.")
    release.bundle(tag, packages[0], folder, keys / "update-private.pem", key)
    return key


def checkout_tag():
    """Prefer the exact release, otherwise use the nearest mainline release."""
    try:
        tags = subprocess.check_output(
            ["git", "tag", "--points-at", "HEAD", "--list", "v[0-9]*"],
            cwd=ROOT,
            text=True,
        ).splitlines()
        if len(tags) > 1:
            raise ValueError("Multiple tags at HEAD. Select one with --tag.")
        if tags:
            return tags[0]
        tag = subprocess.check_output(
            [
                "git",
                "describe",
                "--tags",
                "--first-parent",
                "--match",
                "v[0-9]*",
                "--abbrev=0",
                "HEAD",
            ],
            cwd=ROOT,
            text=True,
        ).strip()
    except (FileNotFoundError, subprocess.CalledProcessError) as exc:
        raise ValueError(
            "No release tag available. Fetch Git history and tags, specify --tag vX.Y.Z, "
            "or run --build as a regular user on a development Pi."
        ) from exc
    print(
        f"Using signed release {tag} with this checkout's setup scripts. "
        "Unreleased UI changes require a new package.",
        flush=True,
    )
    return tag


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument(
        "--build",
        action="store_true",
        help="Build this checkout on an ARM64 development Pi",
    )
    source.add_argument(
        "--tag", help="Exact release, defaults to the nearest mainline release tag"
    )
    source.add_argument("--latest-stable", action="store_true")
    source.add_argument("--bundle", type=Path, help="Local signed release directory")
    parser.add_argument(
        "--public-key",
        type=Path,
        default=Path("/etc/sourccey-kiosk/update-public.pem")
        if Path("/etc/sourccey-kiosk/update-public.pem").exists()
        else ROOT / "deploy/update-public-key.txt",
        help="Trusted key, defaulting to the installed key or this trusted checkout's public key",
    )
    parser.add_argument(
        "--kiosk-user",
        default=os.environ.get("SUDO_USER") or pwd.getpwuid(os.getuid()).pw_name,
    )
    parser.add_argument(
        "--preflight",
        action="store_true",
        help="Check Pi platform and competing processes without changes",
    )
    parser.add_argument(
        "--ui-only", action="store_true", help="Skip robot runtime provisioning"
    )
    parser.add_argument(
        "--offline",
        action="store_true",
        help="Use a local bundle and cached OS packages, keeping the existing runtime",
    )
    parser.add_argument(
        "--release-base-url",
        help="HTTPS product folder containing latest.json, latest.sig and vTAG/ releases",
    )
    parser.add_argument(
        "--skip-battery",
        action="store_true",
        help="Skip automatic GoldenMate 4S gauge commissioning during full setup",
    )
    operation = parser.add_mutually_exclusive_group()
    operation.add_argument(
        "--update",
        action="store_true",
        help="Update only the installed UI, retaining the previous version",
    )
    operation.add_argument(
        "--previous",
        "--rollback",
        dest="previous",
        action="store_true",
        help="Restore the previous UI, or an older --tag/--bundle",
    )
    args = parser.parse_args()
    if args.preflight:
        if (
            args.build
            or args.tag
            or args.latest_stable
            or args.bundle
            or args.update
            or args.previous
        ):
            parser.error("Run --preflight separately from installation or updates.")
        device = updater.Updater()
        device.platform_check()
        device.ensure_host_stopped()
        print("Pi platform and control-process checks passed. No changes made.")
        return
    if args.release_base_url:
        args.release_base_url = updater.release_base(args.release_base_url)
    if args.build and (args.update or args.previous):
        parser.error("Build and install first, or select an update/rollback.")
    if args.offline and not (args.bundle or args.previous):
        parser.error("--offline requires --bundle or --previous")
    if args.offline and (args.tag or args.latest_stable or args.release_base_url):
        parser.error(
            "Offline operations use a local bundle or the saved previous build."
        )
    if args.previous and args.latest_stable:
        parser.error(
            "Select the saved previous build, an older tag, or an older bundle."
        )
    if args.update or args.previous:
        if args.ui_only:
            parser.error("--update and --previous already update only the UI.")
        if not Path("/etc/sourccey-kiosk/updater.json").is_file():
            parser.error("Install the kiosk before updating or rolling back.")
        command = [
            "sudo",
            "/usr/bin/python3",
            ROOT / "deploy/updater.py",
            "rollback" if args.previous else "update",
        ]
        if args.tag:
            command.extend(["--tag", args.tag])
        if args.bundle:
            command.extend(["--bundle", args.bundle.resolve()])
        if args.release_base_url:
            command.extend(["--release-base-url", args.release_base_url])
        subprocess.run(command, check=True)
        return
    if args.offline:
        if not args.bundle:
            parser.error("--offline requires --bundle")
        args.ui_only = True
    device = updater.Updater()
    device.platform_check()
    device.ensure_host_stopped()
    if not (args.build or args.tag or args.latest_stable or args.bundle):
        args.tag = checkout_tag()
    if args.tag:
        updater.release_prefix(args.tag, args.release_base_url)
    progress = Progress.user(
        "build" if args.build else "download",
        runtime_enabled=not args.ui_only,
        version=args.tag[1:] if args.tag else None,
    )
    progress.set("preparing", "Preparing the kiosk setup.")
    try:
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            key = args.public_key.resolve()
            if args.build:
                key = build(folder, progress=progress)
            else:
                if not key.is_file():
                    parser.error(
                        "Supply the independently trusted release key with --public-key"
                    )
                if args.bundle:
                    folder = args.bundle.resolve()
                else:
                    fetch(
                        folder,
                        key,
                        args.tag,
                        base=args.release_base_url,
                        progress=progress,
                    )
            progress.set(
                "installing",
                "Installing the verified kiosk package and configuring the display.",
            )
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
                    *(["--skip-battery"] if args.skip_battery else []),
                    *(
                        ["--release-base-url", args.release_base_url]
                        if args.release_base_url
                        else []
                    ),
                    *(["--offline"] if args.offline else []),
                    *(["--development"] if args.build else []),
                ],
                check=True,
            )
        # Mirror provisioning's display decision in the login user's progress.
        status = Path("/run/sourccey-kiosk-updater/status.json")
        try:
            result = json.loads(status.read_text())
        except (OSError, ValueError):
            result = {}
        if not isinstance(result, dict) or result.get("state") != "installed":
            result = {}
        progress.set(
            "installed",
            result.get(
                "message", "Kiosk installed. Check the terminal for display status."
            ),
            restart_required=result.get("restart_required", False),
        )
    except BaseException as exc:
        progress.set(
            "error",
            str(exc)[:300]
            or "Setup was interrupted. Check the terminal before retrying.",
        )
        raise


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
