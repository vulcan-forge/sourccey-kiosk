"""Read-only post-install checks. Run as the kiosk login after reboot."""

import json
import os
import socket
import subprocess
from pathlib import Path

from robot.station import system_info
from updater import active_control_processes


def main():
    failed = []

    def check(name, ok, detail):
        print("OK" if ok else "CHECK", name, detail)
        if not ok:
            failed.append(name)

    conflicts = active_control_processes()
    check("Control processes stopped for commissioning", not conflicts, str(conflicts))

    for name, args in [
        ("Architecture", ["dpkg", "--print-architecture"]),
        ("Package", ["dpkg-query", "-W", "sourccey-kiosk"]),
        ("Touchscreen", ["systemctl", "--user", "is-active", "sourccey-kiosk.service"]),
        ("Host", ["systemctl", "is-active", "sourccey-host.service"]),
        ("Networking", ["systemctl", "is-active", "NetworkManager.service"]),
    ]:
        result = subprocess.run(args, capture_output=True, text=True)
        detail = (result.stdout or result.stderr).strip()
        check(
            name,
            result.returncode == 0 and (name != "Architecture" or detail == "arm64"),
            detail,
        )
    for name, present in system_info()["devices"].items():
        check(name, present, "detected" if present else "missing")
    for device in ("i2c-1", "spidev0.0"):
        check(device, Path("/dev", device).exists(), "")
    cameras = [
        Path("/dev", name)
        for name in (
            "cameraFrontLeft",
            "cameraFrontRight",
            "cameraWristLeft",
            "cameraWristRight",
            "cameraFrontBottom",
        )
    ]
    targets = [path.resolve() for path in cameras if path.exists()]
    check("Five distinct cameras", len(set(targets)) == 5, str(targets))
    for path in [
        *cameras,
        Path("/dev/lidarFront"),
        Path("/dev/i2c-1"),
        Path("/dev/spidev0.0"),
    ]:
        check("Device access", os.access(path, os.R_OK | os.W_OK), str(path))
    for name, command in [
        ("Microphone capture devices", ["arecord", "-l"]),
        ("USB devices", ["lsusb"]),
    ]:
        try:
            result = subprocess.run(command, capture_output=True, text=True, timeout=5)
            check(
                name, result.returncode == 0, (result.stdout or result.stderr).strip()
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            check(name, False, str(exc))
    try:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(2)
            client.connect("/run/sourccey-host/control")
            client.sendall(b'{"op":"status"}\n')
            state = json.loads(client.makefile("rb").readline(65536))["data"]
            check("Host protocol", state["protocol"] == 1, state["mode"])
            pins = json.loads(Path("/etc/sourccey-kiosk/runtime.json").read_text())
            runtime = state.get("runtime", {})
            check(
                "Running host revision",
                runtime.get("commit") == pins["lerobot-robot-sourccey"],
                str(runtime),
            )
            check(
                "Battery",
                bool(state["sample"].get("battery")),
                "fresh reading required",
            )
    except (OSError, ValueError, KeyError) as exc:
        check("Host socket", False, str(exc))
    print(
        "No motion requested. Device presence alone cannot verify calibration or control."
    )
    return int(bool(failed))


if __name__ == "__main__":
    raise SystemExit(main())
