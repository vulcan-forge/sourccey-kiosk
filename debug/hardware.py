#!/usr/bin/env python3
"""Read the existing kiosk host only. No serial, motor or I2C commands."""

import argparse
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "setup"))
from battery import host_status


def describe(sample):
    motors = sample.get("motors") or {}
    for side in ("left", "right"):
        key = f"{side}_shoulder_lift"
        item = motors.get(key) or {}
        age = item.get("age_s")
        if not (item.get("connected") and type(age) in (float, int) and 0 <= age < 10):
            print(f"{key}  No fresh reply in the host sample")
            continue
        print(f"{key}  Connected, {age:.3f} s old")
        if fault := item.get("outside_travel"):
            print(f"  Encoder {fault['ticks']} outside {fault['min']}..{fault['max']} ticks. Check alignment.")
    print(json.dumps(sample.get("battery"), indent=2, sort_keys=True))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    try:
        data = host_status().get("sample") or {}
        if args.json:
            print(json.dumps({key: data.get(key) for key in ("motors", "battery")}))
        else:
            describe(data)
    except (OSError, ValueError) as exc:
        sys.exit(f"Host unavailable. {exc}")
