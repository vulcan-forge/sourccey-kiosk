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


def capacity_warning(data):
    # Flag inconsistent estimates for the standard pack without rewriting learned data.
    full = data.get("max_capacity_ah")
    left = data.get("remaining_capacity_ah")
    return (
        isinstance(full, (int, float))
        and not 0 < full <= 12
        or isinstance(left, (int, float))
        and (not 0 <= left <= 12 or isinstance(full, (int, float)) and left > full)
    )


def report(data):
    if not data or data.get("error"):
        raise ValueError((data or {}).get("error") or "No current battery sample.")
    print(json.dumps(data, indent=2, sort_keys=True))
    chem = data.get("chem_id")
    if isinstance(chem, int):
        print(f"Chemistry 0x{chem:04X} (GoldenMate target 0x4203)")
    if capacity_warning(data):
        print(
            "Check gauge calibration. Capacity conflicts with the rated 10 Ah pack. "
            "Do not rely on the reported percentage."
        )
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


def capacity_diagnostics(gauge, bus):
    # BQ34Z100-R2 TRM sections 2.1, 2.2 and 3.2. Read only under the CLI's
    # exclusive hardware lock. Keep raw and unfiltered estimates distinct.
    def word(register):
        return bus.read_word_data(0x55, register)

    scale = bus.read_byte_data(0x55, 0x21)
    if scale < 1:
        raise ValueError("Invalid gauge current scale.")
    state = bytes(gauge.read_df_block(82, 0))
    config = bytes(gauge.read_df_block(64, 0))
    return {
        "current_scale": scale,
        "smoothing_enabled": bool(config[3] & 1),
        "design_mah": word(0x3C) * scale,
        "qmax_mah": int.from_bytes(state[:2], "big") * scale,
        "remaining_mah": word(0x04) * scale,
        "full_charge_mah": word(0x06) * scale,
        "unfiltered_remaining_mah": word(0x68) * scale,
        "unfiltered_full_charge_mah": word(0x6A) * scale,
        "cycle_count": word(0x2C),
        "cc_gain_delta_hex": bytes(gauge.read_df_block(104, 0)[:8]).hex(),
    }


def read_capacities():
    from lerobot_robot_sourccey.battery.configure_bq34z100 import BQ34Z100R2
    from smbus2 import SMBus

    with SMBus(1) as bus:
        return capacity_diagnostics(BQ34Z100R2(1, 0x55), bus)


def check_capacities():
    values = read_capacities()
    print(json.dumps(values, indent=2))
    if (
        values["design_mah"] != 10000
        or values["current_scale"] != 1
        or not 0 < values["qmax_mah"] <= 12000
        or not 0 < values["unfiltered_full_charge_mah"] <= 12000
        or not 0 <= values["remaining_mah"] <= values["full_charge_mah"] <= 12000
        or values["full_charge_mah"] == 0
    ):
        print(
            "Check the 10 Ah profile and current calibration against an independent "
            "measurement before relying on capacity or repeating a learning cycle."
        )
        return False
    return True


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
    check_capacities()


# The installer supplies this file on stdin to the pinned, unprivileged runtime.
if __name__ == "__main__" and sys.argv == ["-", "--commission"]:
    if not commission():
        raise SystemExit(20)  # Unverified, no write attempted.
    # Capacity checks are advisory. They never trigger a second write or
    # change the outcome of the mandatory chemistry/learning verification.
    try:
        if not check_capacities():
            raise SystemExit(21)
    except (OSError, ValueError, ImportError, RuntimeError) as exc:
        print(f"Gauge capacity check unavailable. {exc}")
        raise SystemExit(20) from exc
