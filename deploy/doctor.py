"""Read-only post-install checks. Run as the kiosk login after reboot."""

import json
import socket
import subprocess
from pathlib import Path

from robot.station import system_info


def main():
    failed = []

    def check(name, ok, detail):
        print("OK" if ok else "CHECK", name, detail)
        if not ok:
            failed.append(name)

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
    try:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(2)
            client.connect("/run/sourccey-host/control")
            client.sendall(b'{"op":"status"}\n')
            state = json.loads(client.makefile("rb").readline(65536))["data"]
            check("Host protocol", state["protocol"] == 1, state["mode"])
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
