#!/usr/bin/env python3
"""One-time Pi provisioning from a trusted checkout and a signed release bundle."""

from __future__ import annotations

import argparse
import os
import pwd
import re
import shutil
import subprocess
from pathlib import Path

from updater import (
    UpdateError,
    Updater,
    atomic_json,
    read_manifest,
    run,
    verify_package,
)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release_directory", type=Path)
    parser.add_argument(
        "--public-key",
        type=Path,
        required=True,
        help="Public key independently obtained from the release owner",
    )
    parser.add_argument("--kiosk-user", required=True)
    args = parser.parse_args()
    if os.geteuid() != 0:
        parser.error("Run this provisioning command with sudo.")
    os.umask(0o077)
    if not re.fullmatch(r"[a-z_][a-z0-9_-]{0,31}", args.kiosk_user):
        parser.error("Invalid kiosk user.")
    if pwd.getpwnam(args.kiosk_user).pw_uid == 0:
        parser.error("Use an existing non-root kiosk account.")
    updater = Updater()
    updater.platform_check()
    updater.ensure_host_stopped()
    manifest = read_manifest(args.release_directory, args.public_key, stable=False)
    package = verify_package(args.release_directory, manifest)
    trusted = Path("/etc/sourccey-kiosk/update-public.pem")
    if trusted.exists() and trusted.read_bytes() != args.public_key.read_bytes():
        raise UpdateError(
            "An existing trust key differs. Rotate keys explicitly before provisioning."
        )
    run(["apt-get", "update"])
    subprocess.run(
        [
            "apt-get",
            "install",
            "-y",
            str(package.resolve()),
            "xserver-xorg",
            "openbox",
            "lightdm",
            "x11-xserver-utils",
            "dbus-user-session",
            "fonts-dejavu-core",
        ],
        check=True,
    )
    trusted.parent.mkdir(mode=0o755, exist_ok=True)
    trusted.parent.chmod(0o755)
    shutil.copyfile(args.public_key, trusted)
    trusted.chmod(0o644)
    atomic_json(
        Path("/etc/sourccey-kiosk/updater.json"), {"kiosk_user": args.kiosk_user}, 0o600
    )
    state = Path("/var/lib/sourccey-kiosk-updater")
    state.mkdir(mode=0o700, exist_ok=True)
    installed = state / "installed"
    if installed.exists():
        shutil.rmtree(installed)
    installed.mkdir(mode=0o700)
    for filename in ("update.json", "update.sig", manifest["package"]["file"]):
        shutil.copyfile(args.release_directory / filename, installed / filename)
    Path("/run/sourccey-kiosk-updater").mkdir(mode=0o755, exist_ok=True)
    Path("/run/sourccey-kiosk-updater").chmod(0o755)
    subprocess.run(["groupadd", "--system", "--force", "sourccey-kiosk"], check=True)
    subprocess.run(
        ["usermod", "--append", "--groups", "sourccey-kiosk", args.kiosk_user],
        check=True,
    )
    settings = Path("/etc/lightdm/lightdm.conf.d/90-sourccey-kiosk.conf")
    settings.parent.mkdir(parents=True, exist_ok=True)
    content = f"[Seat:*]\nautologin-user={args.kiosk_user}\nautologin-user-timeout=0\nuser-session=sourccey-kiosk\nautologin-session=sourccey-kiosk\n"
    if settings.exists() and settings.read_text() != content:
        shutil.copyfile(settings, settings.with_suffix(".conf.bak"))
    settings.write_text(content)
    settings.chmod(0o644)
    run(["systemctl", "daemon-reload"])
    run(["systemctl", "enable", "lightdm.service"])
    run(["systemctl", "enable", "--now", "sourccey-kiosk-check.timer"])
    print(
        "Provisioned. Reboot when ready to activate the kiosk session and group membership."
    )
    print(
        "Robot runtime and calibration were not installed or started by this command."
    )


if __name__ == "__main__":
    main()
