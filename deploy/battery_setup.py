"""Commission the standard GoldenMate 12.8 V 10 Ah pack during full Pi setup."""

import hashlib
import json
import subprocess
import sys
from pathlib import Path

PACKAGE = "lerobot_robot_sourccey.battery"
CONFIG = PACKAGE + ".configure_bq34z100"
IMAGE = "0100_2_01-bq34z100.df.fs"
IMAGE_SHA256 = "ae913f11641c178d9a5af4de4e15bd536638c73820994d15acd3e55d25116192"


FIRMWARE = "0100_2_01-bq34z100.bq.fs"
FIRMWARE_SHA256 = "f2d89a65c2fd93421c3eaf5c0405026e3cb5038293815f8ef641034f8a499fa2"
LEARNED = (0x4203, 0x06)
FACTORY = {(0x0107, 0x00), (0x0107, 0x04)}


def read(*args):
    output = subprocess.check_output(
        [sys.executable, "-I", "-m", CONFIG, *args], text=True, timeout=30
    )
    return json.loads(output)


def gauge_state():
    info = read("info")
    print(f"Gauge {info['device_type']}, firmware {info['fw_version']}", flush=True)
    if (int(info["device_type"], 0), int(info["fw_version"], 0)) != (0x0100, 0x0201):
        raise ValueError(
            "Unsupported gauge or firmware. Expected BQ34Z100 0x0100/0x0201."
        )
    chem = int(info["chem_id"], 0)
    status = int(read("read-field", "--field", "update_status")["value"], 0)
    print(f"Battery chemistry 0x{chem:04X}, Update Status 0x{status:02X}", flush=True)
    return chem, status


def commission():
    try:
        state = gauge_state()
    except (
        OSError,
        ValueError,
        TypeError,
        KeyError,
        subprocess.SubprocessError,
    ) as exc:
        print(f"Battery setup skipped. Could not verify gauge. {exc}", flush=True)
        return False
    if state == LEARNED:
        print("GoldenMate gauge already learned. Preserving calibration.")
        return True
    # A learning flag alone cannot identify the pack. Never reset a learned
    # gauge, a partially learned 0x05 gauge, or an unfamiliar chemistry.
    if state not in FACTORY:
        print("Battery setup skipped. Review the existing gauge profile before use.")
        return False
    reflash(state)
    return True


def reflash(state, *, firmware=False, dry_run=False):
    from lerobot_robot_sourccey.battery.golden import flash_bq34z100 as flash

    image = Path(flash.__file__).with_name(FIRMWARE if firmware else IMAGE)
    expected = FIRMWARE_SHA256 if firmware else IMAGE_SHA256
    if hashlib.sha256(image.read_bytes()).hexdigest() != expected:
        raise ValueError("Unexpected GoldenMate battery image. No write attempted.")
    flash.run_flashstream_file(fs_file=image, bus=1, dry_run=True, strict_compare=True)
    if dry_run:
        print("Image checksum and command parsing passed. No flash attempted.")
        return
    if gauge_state() != state:
        raise ValueError(
            "Gauge changed during the preflight check. No write attempted."
        )
    print(
        "Programming GoldenMate gauge. Keep power connected until verified.", flush=True
    )
    flash.run_flashstream_file(fs_file=image, bus=1, dry_run=False, strict_compare=True)
    if gauge_state() != LEARNED:
        raise RuntimeError(
            "Battery verification failed. Expected chemistry 0x4203 and status 0x06."
        )
    print("Verified GoldenMate chemistry and learned status.")


def report(data):
    if not data or data.get("error"):
        raise ValueError((data or {}).get("error") or "No current battery sample.")
    print(json.dumps(data, indent=2, sort_keys=True))
    chem = data.get("chem_id")
    if isinstance(chem, int):
        print(f"Chemistry 0x{chem:04X} (GoldenMate target 0x4203)")
    voltage = data.get("voltage")
    if (
        not isinstance(voltage, (float, int))
        or not 6 <= voltage <= 18
        or chem != LEARNED[0]
        or not isinstance(data.get("max_error"), (int, float))
        or not 0 <= data["max_error"] < 90
        or data.get("healthy") is False
    ):
        print("Unreliable charge estimate. Check the pack voltage and gauge profile.")
    else:
        current = data.get("current_a")
        if isinstance(current, (float, int)):
            print(
                "Charging" if current > 0 else "Discharging" if current < 0 else "Idle"
            )


def diagnose():
    state = gauge_state()
    if state == LEARNED:
        print("Expected GoldenMate chemistry and learning status.")
    elif state in FACTORY:
        print("Factory profile. Full setup can commission this gauge.")
    else:
        print("Existing profile needs review. Automatic setup will preserve it.")
    from dataclasses import asdict

    from lerobot_robot_sourccey.battery.battery import get_battery_data

    report(asdict(get_battery_data()))


# The installer supplies this file on stdin to the pinned, unprivileged runtime.
if __name__ == "__main__" and sys.argv == ["-", "--commission"]:
    if not commission():
        raise SystemExit(20)  # Unverified, no write attempted.
