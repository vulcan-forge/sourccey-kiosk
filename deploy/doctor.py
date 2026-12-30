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
                runtime.get("implementation") == pins.get("implementation") == "native"
                and pins.get("protocol_version") == 3
                and bool(runtime.get("version"))
                and runtime["version"] == pins.get("version"),
                str(runtime),
            )
            sample = state["sample"]
            control = sample.get("control") or {}
            check(
                "Observation service disarmed and exclusive",
                state.get("mode") == "observe"
                and not state.get("stopping")
                and control.get("actions_enabled") is False
                and not control.get("owner")
                and not control.get("drivers")
                and conflicts == [(str(sample.get("pid")), "sourccey-host")],
                str(conflicts),
            )
            battery = sample.get("battery") or {}
            voltage = battery.get("voltage")
            chem = battery.get("chem_id")
            chem_label = f"0x{chem:04X}" if isinstance(chem, int) else "unavailable"
            check(
                "Battery",
                isinstance(voltage, (int, float))
                and 6 <= voltage <= 18
                and battery.get("chem_id") == 0x4203
                and isinstance(battery.get("max_error"), (int, float))
                and 0 <= battery["max_error"] < 90
                and battery.get("healthy") is not False
                and not battery.get("error"),
                f"Pack voltage {voltage} V, chemistry {chem_label} "
                f"(expected 0x4203), max error {battery.get('max_error')}%",
            )
            if "imu" in sample:
                check(
                    "IMU",
                    sample["imu"] is True,
                    "Check the IMU identity and I2C wiring.",
                )
    except (OSError, ValueError, KeyError) as exc:
        check("Host socket", False, str(exc))
    if Path("/run/sourccey-host/audio-control").exists():
        try:
            with socket.socket(socket.AF_UNIX) as client:
                client.settimeout(4)
                client.connect("/run/sourccey-host/audio-control")
                client.sendall(b'{"op":"audioStatus"}\n')
                reply = json.loads(client.makefile("rb").readline(65536))
                if "error" in reply:
                    raise ValueError(reply["error"])
                audio = reply["data"]
                for device, direction in (
                    ("speaker", "playback"),
                    ("microphone", "microphone"),
                ):
                    reason = audio.get(device + "_error")
                    connected = audio.get(device + "_connected") is True
                    enabled = audio.get(direction + "_enabled")
                    check(
                        device.title(),
                        connected and not reason,
                        reason
                        or (
                            "Connected, " + ("on" if enabled else "off")
                            if connected
                            else "Unavailable"
                        ),
                    )
        except (OSError, ValueError, KeyError) as exc:
            check("Host audio", False, str(exc))
    print(
        "No motion requested. Device presence alone cannot verify calibration or control."
    )
    return int(bool(failed))


if __name__ == "__main__":
    raise SystemExit(main())
