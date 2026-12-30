"""Install the native host from the verified ARM64 package under the motion lock."""

import grp
import json
import os
import pwd
import re
import runpy
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
# The installer is invoked with -I, which omits its directory from sys.path.
Progress = runpy.run_path(str(HERE / "progress.py"))["Progress"]


def install_file(dest, content, mode=0o644):
    path = Path(dest)
    path.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
    path.write_text(content)
    path.chmod(mode)


def configure_audio(path, home, proc=Path("/proc/asound")):
    default = {
        "enabled": True,
        "profile_id": "default",
        "speaker_devices": {"speaker": "default"},
        "microphone_devices": {"microphone": "default"},
        "playback_allowed": True,
        "microphone_allowed": True,
        "ledger_path": str(home / ".cache/sourccey/events.sqlite"),
        "recording_root": str(home / ".cache/sourccey/audio"),
    }
    # Preserve custom policies, routes and mixer selections. An earlier setup
    # mapped just playback, leaving capture vulnerable to changing USB order.
    existing = json.loads(path.read_text()) if path.exists() else None
    profile = default
    try:
        adapters = [
            device.parent
            for device in proc.glob("card[0-9]*/usbid")
            if device.read_text().strip() == "0c76:1203"
        ]
        if len(adapters) == 1:
            card = (adapters[0] / "id").read_text().strip()
            if re.fullmatch(r"[A-Za-z_][A-Za-z_0-9]*", card):
                pcm = f"plughw:CARD={card},DEV=0"
                speaker_only = dict(
                    default,
                    speaker_devices={"speaker": pcm},
                    mixer_card=card,
                    mixer_control="Speaker",
                )
                if existing is None or existing == default or existing == speaker_only:
                    profile = dict(speaker_only, microphone_devices={"microphone": pcm})
    except OSError:
        pass
    if existing is None or (profile != default and profile != existing):
        install_file(path, json.dumps(profile, indent=2) + "\n")


def seed_audio_preferences(profile, home):
    """Seed only missing preferences in the local audio ledger."""
    if profile.get("enabled") is not True or profile.get("profile_id") != "default":
        return
    ledger = home / ".cache/sourccey/events.sqlite"
    if profile.get("ledger_path") != str(ledger):
        return
    directions = [
        (direction, 1)
        for direction in ("playback", "microphone")
        if profile.get(direction + "_allowed") is True
    ]
    if not directions:
        return
    ledger.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    db = sqlite3.connect(ledger)
    try:
        with db:
            db.execute(
                "CREATE TABLE IF NOT EXISTS audio_preferences (direction TEXT PRIMARY KEY, enabled INTEGER)"
            )
            db.executemany(
                "INSERT OR IGNORE INTO audio_preferences (direction, enabled) VALUES (?, ?)",
                directions,
            )
    finally:
        db.close()


def setup_audio(user, home):
    configure_audio(Path("/etc/sourccey-kiosk/events.json"), home)
    # The ledger lives in a user-writable directory. Never open it as root.
    subprocess.run(
        [
            "runuser",
            "-u",
            user,
            "--",
            "/usr/bin/python3",
            "-I",
            str(HERE / "runtime_setup.py"),
            "--audio-defaults",
        ],
        check=True,
        cwd=home,
    )


def account_home(user):
    if not re.fullmatch(r"[a-z_][a-z0-9_-]{0,31}", user):
        raise ValueError("Invalid kiosk account.")
    account = pwd.getpwnam(user)
    if account.pw_uid == 0:
        raise ValueError("The robot service must be unprivileged.")
    return Path(account.pw_dir)


def activate_host(user):
    """Run only after the updater has stopped controllers and locked motion.

    The signed Debian package owns the executable in provisioning. Stage the
    bytes on the destination filesystem and run its device-free probe as the
    kiosk account before replacing the last known executable.
    """
    account_home(user)
    pins = (HERE / "robot/runtime.json").read_text()
    spec = json.loads(pins)
    if (
        spec.get("implementation") != "native"
        or spec.get("protocol_version") != 3
        or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", spec.get("version", ""))
    ):
        raise ValueError("Unsupported native runtime metadata.")
    source = HERE / "robot/sourccey-host"
    destination = Path("/opt/sourccey-host/sourccey-host")
    destination.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
    destination.parent.chmod(0o755)
    with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as temp:
        staged = Path(temp.name)
    try:
        shutil.copyfile(source, staged)
        staged.chmod(0o755)
        result = subprocess.run(
            ["runuser", "-u", user, "--", str(staged), "--self-test"],
            check=True,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=15,
            cwd="/",
        )
        if not result.stdout.startswith(f"Native host {spec['version']} protocol 3,"):
            raise ValueError(
                "Packaged native host version does not match its metadata."
            )
        staged.replace(destination)
    finally:
        staged.unlink(missing_ok=True)
    install_file(
        "/etc/systemd/system/sourccey-host.service",
        (HERE / "systemd/sourccey-host.service").read_text(),
    )
    install_file(
        "/etc/systemd/system/sourccey-host.service.d/account.conf",
        f"[Service]\nUser={user}\n",
    )
    install_file("/etc/sourccey-kiosk/runtime.json", pins)
    subprocess.run(["systemctl", "daemon-reload"], check=True)


def install(user):
    progress = Progress(
        "/run/sourccey-kiosk-updater/status.json", "runtime", resume=True
    )
    progress.set("repairing_runtime", "Installing the packaged native robot service.")
    home = account_home(user)
    runpy.run_path(str(HERE / "hardware_setup.py"))["install"]()
    groups = [
        g.gr_name
        for g in grp.getgrall()
        if g.gr_name in ("dialout", "gpio", "i2c", "spi", "video", "audio", "render")
    ]
    subprocess.run(["usermod", "-aG", ",".join(groups), user], check=True)
    rules = Path("/etc/udev/rules.d/99-robot-hardware-ports.rules")
    content = (HERE / "robot" / rules.name).read_text()
    aliases = set(re.findall(r'SYMLINK\+="([^"]+)"', content))
    for other in rules.parent.glob("*.rules"):
        if other == rules:
            continue
        if any('"' + alias + '"' in other.read_text() for alias in aliases):
            raise ValueError(
                f"Resolve duplicate hardware aliases in {other} before provisioning"
            )
    if rules.exists() and rules.read_text() != content:
        if not rules.with_suffix(".backup").exists():
            shutil.copy2(rules, rules.with_suffix(".backup"))
    install_file(rules, content)
    subprocess.run(["udevadm", "control", "--reload-rules"], check=True)
    subprocess.run(
        [
            "udevadm",
            "trigger",
            "--subsystem-match=tty",
            "--subsystem-match=video4linux",
        ],
        check=True,
    )
    subprocess.run(["udevadm", "settle", "--timeout=10"], check=True)
    install_file(
        "/etc/tmpfiles.d/sourccey.conf",
        "f /run/sourccey-motion.lock 0644 root root -\n",
    )
    subprocess.run(
        ["systemd-tmpfiles", "--create", "/etc/tmpfiles.d/sourccey.conf"], check=True
    )
    # User-owned calibration and pairing files are never opened as root.
    subprocess.run(
        [
            "runuser",
            "-u",
            user,
            "--",
            "/usr/bin/python3",
            "-I",
            str(HERE / "migrate_profile.py"),
        ],
        check=True,
        cwd=home,
        stdin=subprocess.DEVNULL,
    )
    setup_audio(user, home)
    activate_host(user)
    subprocess.run(["systemctl", "enable", "sourccey-host.service"], check=True)
    progress.set(
        "runtime_installed",
        "The native robot service is installed. Motor actions remain off.",
        pi_devices_configured=True,
    )


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--activate-host":
        activate_host(sys.argv[2])
    elif sys.argv[1:] == ["--audio-defaults"]:
        if os.geteuid() == 0:
            raise SystemExit("Set audio preferences as the kiosk account.")
        os.umask(0o077)
        seed_audio_preferences(
            json.loads(Path("/etc/sourccey-kiosk/events.json").read_text()),
            Path(pwd.getpwuid(os.getuid()).pw_dir),
        )
    elif len(sys.argv) == 2:
        install(sys.argv[1])
    else:
        raise SystemExit("Expected a kiosk account.")
