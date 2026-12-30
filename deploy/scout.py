#!/usr/bin/env python3
"""Read-only pre-install inventory. Run from a checkout or stream over SSH stdin.

No sudo, device streams, network probes, service changes or credential reads.
This report is an inventory, not permission to move or install on the robot.
"""

import grp
import json
import os
import platform
import pwd
import shutil
import subprocess
from pathlib import Path

ALIASES = (
    "robotLeftArm",
    "robotRightArm",
    "cameraFrontLeft",
    "cameraFrontRight",
    "cameraWristLeft",
    "cameraWristRight",
    "cameraFrontBottom",
    "lidarFront",
    "i2c-1",
    "spidev0.0",
)


def read(path):
    try:
        return Path(path).read_text().strip().strip("\0")
    except (OSError, UnicodeError):
        return None


def units(user=False):
    command = [
        "systemctl",
        *(["--user"] if user else []),
        "list-unit-files",
        "--type=service",
        "--no-legend",
        "--no-pager",
    ]
    try:
        result = subprocess.run(command, capture_output=True, text=True, timeout=5)
    except (OSError, subprocess.TimeoutExpired):
        return {"available": False, "units": []}
    names = []
    for line in result.stdout.splitlines():
        columns = line.split()
        if len(columns) >= 2 and any(
            name in columns[0].lower()
            for name in ("sourccey", "lerobot", "vulcan", "lightdm", "networkmanager")
        ):
            names.append({"name": columns[0], "enabled_state": columns[1]})
    active = []
    active_available = False
    try:
        result_active = subprocess.run(
            [
                "systemctl",
                *(["--user"] if user else []),
                "list-units",
                "--all",
                "--type=service",
                "--plain",
                "--no-legend",
                "--no-pager",
            ],
            capture_output=True,
            text=True,
            timeout=5,
        )
        active_available = result_active.returncode == 0
        for line in result_active.stdout.splitlines():
            columns = line.split()
            if len(columns) >= 4 and any(
                name in columns[0].lower()
                for name in (
                    "sourccey",
                    "lerobot",
                    "vulcan",
                    "lightdm",
                    "networkmanager",
                )
            ):
                active.append(
                    {"name": columns[0], "active": columns[2], "sub": columns[3]}
                )
    except (OSError, subprocess.TimeoutExpired):
        pass
    return {
        "available": result.returncode == 0,
        "units": names,
        "active_available": active_available,
        "active_units": active,
    }


def device(name):
    path = Path("/dev") / name
    try:
        present = path.exists()
        return {
            "name": name,
            "present": present,
            "target": str(path.resolve()) if present else None,
            "readable": os.access(path, os.R_OK),
            "writable": os.access(path, os.W_OK),
        }
    except (OSError, RuntimeError):
        return {"name": name, "present": None}


def main():
    home = Path.home()
    model = read("/proc/device-tree/model")
    os_release = {}
    for line in (read("/etc/os-release") or "").splitlines():
        key, _, value = line.partition("=")
        if key in ("ID", "ID_LIKE", "VERSION_ID", "VERSION_CODENAME", "PRETTY_NAME"):
            os_release[key] = value.strip('"')
    backlights = []
    for path in sorted(Path("/sys/class/backlight").glob("*")):
        backlights.append(
            {
                "name": path.name,
                "brightness": read(path / "brightness"),
                "max_brightness": read(path / "max_brightness"),
                "writable": os.access(path / "brightness", os.W_OK),
            }
        )
    memory = {}
    for line in (read("/proc/meminfo") or "").splitlines():
        key, _, value = line.partition(":")
        if key in ("MemTotal", "MemAvailable"):
            memory[key] = value.strip()
    restore_paths = [
        # Preserve existing calibration and pairing identities through migration.
        home / ".local/share/sourccey",
        home / ".config/sourccey-kiosk",
        home / ".local/share/sourccey/calibration",
        home / ".local/share/sourccey/pairing",
        Path("/etc/systemd/system/sourccey-host.service.d"),
        home / ".config/autostart",
        home / ".config/labwc/autostart",
        home / ".config/lxsession/LXDE-pi/autostart",
        home / ".config/wayfire.ini",
        home / ".config/systemd/user",
        Path("/etc/udev/rules.d"),
        Path("/etc/lightdm/lightdm.conf"),
        Path("/etc/lightdm/lightdm.conf.d"),
        Path("/boot/firmware/config.txt"),
        Path("/boot/config.txt"),
        Path("/etc/sourccey-kiosk"),
    ]
    try:
        groups = [grp.getgrgid(group).gr_name for group in os.getgroups()]
    except KeyError:
        groups = []
    report = {
        "schema": 1,
        "read_only": True,
        "system": {
            "model": model,
            "pi5_detected": "Raspberry Pi 5" in model if model else None,
            "architecture": platform.machine(),
            "os": os_release,
            "login": pwd.getpwuid(os.getuid()).pw_name,
            "groups": groups,
            "memory": memory,
            "home_free_bytes": shutil.disk_usage(home).free,
        },
        "system_services": units(),
        "user_services": units(user=True),
        "native_host_installed": Path("/opt/sourccey-host/sourccey-host").is_file(),
        "devices": [device(name) for name in ALIASES],
        "backlights": backlights,
        "restore_inventory": [
            {"path": str(path), "exists": path.exists()} for path in restore_paths
        ],
        "user_autostart_files": [
            path.name for path in sorted((home / ".config/autostart").glob("*.desktop"))
        ],
        "udev_rule_files": [
            path.name for path in sorted(Path("/etc/udev/rules.d").glob("*.rules"))
        ],
        "note": "No motion or configuration changes requested. Calibration, power and motor readiness remain unverified.",
    }
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
