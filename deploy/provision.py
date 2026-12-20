#!/usr/bin/env python3
"""One-time Pi provisioning from a trusted checkout and a signed release bundle."""

from __future__ import annotations

import argparse
import json
import os
import pwd
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

from hardware_setup import activate_devices
from progress import Progress
from runtime_setup import ensure_imu, setup_audio
from updater import (
    UpdateError,
    Updater,
    atomic_json,
    cached_archives,
    motion_lock,
    read_manifest,
    release_base,
    run,
    verify_package,
)

MOTION_LOCK = Path("/run/sourccey-motion.lock")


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
    parser.add_argument("--runtime", action="store_true")
    parser.add_argument("--skip-battery", action="store_true")
    parser.add_argument("--development", action="store_true")
    parser.add_argument(
        "--offline", action="store_true", help="Use cached OS packages only"
    )
    parser.add_argument("--release-base-url")
    args = parser.parse_args()
    if args.release_base_url:
        args.release_base_url = release_base(args.release_base_url)
    if os.geteuid() != 0:
        parser.error("Run this provisioning command with sudo.")
    os.umask(0o077)
    if not re.fullmatch(r"[a-z_][a-z0-9_-]{0,31}", args.kiosk_user):
        parser.error("Invalid kiosk user.")
    if pwd.getpwnam(args.kiosk_user).pw_uid == 0:
        parser.error("Use an existing non-root kiosk account.")
    updater = Updater()
    updater.platform_check()
    battery_warning = ""
    with updater.lock():
        if args.runtime:
            # On a fresh Pi tmpfiles has not run yet. Hold the same lock as
            # the host from staging through the final gauge verification.
            if not MOTION_LOCK.exists():
                MOTION_LOCK.touch(exist_ok=False)
                MOTION_LOCK.chmod(0o644)
        with motion_lock(MOTION_LOCK), tempfile.TemporaryDirectory() as tmp:
            updater.ensure_host_stopped()
            if (updater.state / "transaction.json").exists():
                raise UpdateError("Recover the interrupted update first.")
            # Install exactly the bytes verified in root-owned staging.
            stage = Path(tmp)
            shutil.copyfile(args.public_key, stage / "key")
            args.public_key = stage / "key"
            for name in ("update.json", "update.sig"):
                shutil.copyfile(args.release_directory / name, stage / name)
            manifest = read_manifest(stage, args.public_key, stable=False)
            name = manifest["package"]["file"]
            shutil.copyfile(args.release_directory / name, stage / name)
            args.release_directory = stage
            progress = install(args, manifest)
            if args.runtime and not args.skip_battery:
                try:
                    battery_warning = commission_battery(args.kiosk_user, progress)
                except (OSError, ValueError, subprocess.SubprocessError) as exc:
                    progress.set(
                        "error",
                        f"Battery setup failed. Check the gauge before use. {exc}",
                    )
                    raise
        # As in runtime repair, release the motion lock before starting the host.
        try:
            activate(progress, args.runtime, battery_warning)
        except (OSError, subprocess.SubprocessError) as exc:
            progress.set(
                "error", f"Kiosk installed but service activation failed. {exc}"
            )
            raise


def installed_python():
    # Use the installed release's interpreter, always as its unprivileged owner.
    unit = Path("/etc/systemd/system/sourccey-host.service.d/account.conf")
    match = re.search(r"^Environment=KIOSK_PYTHON=(/[^\s]+)$", unit.read_text(), re.M)
    if not match:
        raise ValueError("Cannot identify the installed robot interpreter.")
    return match[1]


def commission_battery(user, progress):
    if not Path("/dev/i2c-1").exists():
        return (
            "Battery unchecked. Reboot, check I2C, stop the host and rerun full setup."
        )
    progress.set(
        "repairing_runtime",
        "Checking the GoldenMate battery gauge. Keep power connected.",
    )
    result = subprocess.run(
        ["runuser", "-u", user, "--", installed_python(), "-I", "-", "--commission"],
        input=Path(__file__).with_name("battery_setup.py").read_bytes(),
        cwd="/",
    )
    if result.returncode == 21:
        return "Battery capacity looks inconsistent. Check the 10 Ah profile and current calibration before relying on the charge estimate."
    if result.returncode == 20:
        return "Battery profile unverified. Check wiring and run setup/battery.py diagnose with the host stopped."
    result.check_returncode()
    return ""


def display_in_use():
    # LightDM may already be showing a greeter after apt installed it.
    try:
        sessions = run(["loginctl", "list-sessions", "--no-legend", "--no-pager"])
        for line in sessions.stdout.splitlines():
            if not line.strip():
                continue
            session = line.split()[0]
            details = run(
                [
                    "loginctl",
                    "show-session",
                    session,
                    "-p",
                    "Class",
                    "-p",
                    "Type",
                    "-p",
                    "Service",
                ]
            ).stdout.splitlines()
            if {"Class=greeter", "Type=tty", "Service=sshd"}.intersection(details):
                continue
            if "Class=manager" in details or "Class=manager-early" in details:
                continue
            return True
        return False
    except (OSError, subprocess.SubprocessError):
        return True


def activate(progress, runtime, battery_warning=""):
    if runtime:
        print("Starting the robot host with motor actions disabled.", flush=True)
        run(["systemctl", "start", "sourccey-host.service"])
        print("Reboot before hardware tests if Pi boot settings changed.", flush=True)
    busy = display_in_use()
    if busy:
        message = (
            "Kiosk installed. Left the display untouched because a desktop may be in use. "
            "Save your work, then run sudo systemctl restart lightdm from SSH."
        )
    else:
        print("Starting the kiosk session through LightDM.", flush=True)
        run(["systemctl", "restart", "lightdm.service"])
        message = "Kiosk installed. LightDM restarted. Motor actions remain off."
    if battery_warning:
        message += " " + battery_warning
    progress.set("installed", message, restart_required=busy)
    print(message)


def session_override(content):
    # lightdm.conf is read after all drop-ins. Retain unrelated seat options.
    seat = False
    lines = []
    for line in content.splitlines(keepends=True):
        if line.strip().startswith("["):
            seat = line.strip() in ("[Seat:*]", "[Seat:seat0]", "[SeatDefaults]")
        if seat and re.match(
            r"^\s*(autologin-user(?:-timeout)?|autologin-session|user-session)\s*=",
            line,
        ):
            line = "# sourccey-kiosk replaced " + line
        lines.append(line)
    return "".join(lines)


def install_runtime(user, progress):
    subprocess.run(
        [
            "/usr/bin/python3",
            "-I",
            "/usr/lib/sourccey-kiosk/provision/runtime_setup.py",
            user,
        ],
        check=True,
    )
    # A newer signed installer confirms it applied the Pi defaults in this
    # operation. Older packages still need the checkout's compatibility steps.
    status = json.loads(progress.path.read_text())
    if (
        status.get("state") == "runtime_installed"
        and status.get("operation_id") == progress.data["operation_id"]
        and status.get("pi_devices_configured") is True
    ):
        return
    activate_devices()
    ensure_imu(user, installed_python())
    setup_audio(user, Path(pwd.getpwnam(user).pw_dir))


def install(args, manifest):
    os.umask(0o022)
    package = verify_package(args.release_directory, manifest)
    progress = Progress(
        "/run/sourccey-kiosk-updater/status.json",
        "build" if args.development else "download",
        version=manifest["version"],
        runtime_enabled=args.runtime,
    )
    progress.set(
        "installing", "Installing the verified kiosk package and system services."
    )
    trusted = Path("/etc/sourccey-kiosk/update-public.pem")
    if trusted.exists() and trusted.read_bytes() != args.public_key.read_bytes():
        raise UpdateError(
            "An existing trust key differs. Rotate keys explicitly before provisioning."
        )
    if not args.offline and not args.development:  # build() already refreshed apt
        run(["apt-get", "update"])
    subprocess.run(
        [
            "apt-get",
            "install",
            "-y",
            *(["--no-download"] if args.offline else []),
            "xserver-xorg",
            "openbox",
            "lightdm",
            "x11-xserver-utils",
            "dbus-user-session",
            "fonts-dejavu-core",
            "network-manager",
            "dnsmasq-base",
            "python3-pexpect",
        ],
        check=True,
    )
    with cached_archives(package, manifest) as archives:
        subprocess.run(
            [
                "apt-get",
                "install",
                "-y",
                "--reinstall",
                *(["--no-download"] if args.offline else []),
                "-o",
                f"Dir::Cache::archives={archives}",
                str(package.resolve()),
            ],
            check=True,
        )
    if args.runtime:
        progress.set(
            "repairing_runtime", "Installing this release's pinned robot runtime."
        )
        install_runtime(args.kiosk_user, progress)
    trusted.parent.mkdir(mode=0o755, exist_ok=True)
    trusted.parent.chmod(0o755)
    shutil.copyfile(args.public_key, trusted)
    trusted.chmod(0o644)
    config = Path("/etc/sourccey-kiosk/updater.json")
    existing = json.loads(config.read_text()) if config.exists() else {}
    existing["kiosk_user"] = args.kiosk_user
    if args.release_base_url:
        existing["release_base"] = args.release_base_url
    atomic_json(config, existing, 0o600)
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
        ["usermod", "--append", "--groups", "sourccey-kiosk,video", args.kiosk_user],
        check=True,
    )
    main_config = Path("/etc/lightdm/lightdm.conf")
    if main_config.exists():
        original = main_config.read_text()
        updated = session_override(original)
        if updated != original:
            backup = main_config.with_suffix(".conf.before-sourccey-kiosk")
            if not backup.exists():
                shutil.copy2(main_config, backup)
            main_config.write_text(updated)
    settings = Path("/etc/lightdm/lightdm.conf.d/zz-sourccey-kiosk.conf")
    settings.parent.mkdir(parents=True, exist_ok=True)
    content = f"[Seat:*]\nautologin-user={args.kiosk_user}\nautologin-user-timeout=0\nuser-session=sourccey-kiosk\nautologin-session=sourccey-kiosk\n"
    if settings.exists() and settings.read_text() != content:
        shutil.copyfile(settings, settings.with_suffix(".conf.bak"))
    settings.write_text(content)
    settings.chmod(0o644)
    run(["systemctl", "daemon-reload"])
    run(["systemctl", "enable", "lightdm.service"])
    run(["systemctl", "set-default", "graphical.target"])
    run(
        [
            "systemctl",
            "disable" if args.development else "enable",
            "--now",
            "sourccey-kiosk-check.timer",
        ]
    )
    return progress


if __name__ == "__main__":
    main()
