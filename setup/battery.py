#!/usr/bin/env python3
"""Inspect, qualify or restore the GoldenMate 12.8 V 10 Ah 4S LiFePO4 gauge on an installed Pi."""

import argparse
import json
import os
import pwd
import re
import socket
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "deploy"))
import battery_learning as learning
import battery_setup as battery
from updater import UpdateError, motion_lock

UNIT = Path("/etc/systemd/system/sourccey-host.service.d/account.conf")
LOCK = Path("/run/sourccey-motion.lock")
CONTROL = "/run/sourccey-host/control"


def host_status():
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(3)
        client.connect(CONTROL)
        client.sendall(b'{"op":"status"}\n')
        reply = json.loads(client.makefile("rb").readline(65536))
    if "error" in reply:
        raise ValueError(reply["error"])
    return reply["data"]


def live_status():
    battery.report(host_status()["sample"].get("battery"))
    print("Live host sample. Use diagnose with the host stopped for Update Status.")


def require_stopped():
    state = subprocess.check_output(
        ["systemctl", "show", "sourccey-host.service", "-p", "ActiveState", "--value"],
        text=True,
        timeout=5,
    ).strip()
    if state not in ("inactive", "failed"):
        raise ValueError(
            "Stop the robot host before direct gauge access. See docs/battery.md."
        )


def run_lock():
    path = learning.ROOT / "session.lock"
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    path.touch(mode=0o600, exist_ok=True)
    return motion_lock(path)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    commands = parser.add_subparsers(dest="action")
    commands.add_parser(
        "status", help="Read the running host's battery sample (default)"
    )
    commands.add_parser(
        "diagnose", help="Read gauge identity, Update Status and raw measurements"
    )
    commands.add_parser(
        "backup", help="Save calibration, settings and learned blocks for review"
    )
    check = commands.add_parser(
        "calibrate",
        allow_abbrev=False,
        help="Check calibration against independent measurements (read only)",
    )
    check.add_argument(
        "--reference-ma",
        type=int,
        required=True,
        help="Signed meter current in mA (negative for discharge)",
    )
    check.add_argument(
        "--reference-mv", type=int, required=True, help="Meter voltage in mV"
    )
    learn = commands.add_parser(
        "learn",
        allow_abbrev=False,
        help="Guided robot load check, or supervise a prepared bench cycle",
    )
    learn.add_argument(
        "--bench",
        action="store_true",
        help="Monitor a prepared 0x04 gauge with external cutoff and separately powered logger",
    )
    commands.add_parser(
        "progress",
        help="Show latest stored sample and phase, without accessing the gauge",
    )
    commands.add_parser("export", help="Package a completed bench run for review")
    flash = commands.add_parser(
        "reflash",
        help="Restore the learned profile, including on an already learned gauge",
        allow_abbrev=False,
    )
    flash.add_argument(
        "--firmware", action="store_true", help="Also replace gauge firmware 0x0201"
    )
    mode = flash.add_mutually_exclusive_group(required=True)
    mode.add_argument(
        "--dry-run",
        action="store_true",
        help="Check gauge and image without programming",
    )
    mode.add_argument(
        "--confirm-goldenmate",
        action="store_true",
        help="Overwrite existing calibration and learning on the standard pack",
    )
    args = parser.parse_args(argv)
    if args.action in (None, "status"):
        live_status()
        return

    if args.action == "progress":
        return learning.progress(learning.ROOT)
    if args.action == "export":
        return learning.export(learning.ROOT)
    if args.action == "learn" and not args.bench:
        if not sys.stdin.isatty():
            raise ValueError("Run the guided load check in an interactive terminal.")
        with run_lock():
            return learning.survey(host_status, learning.ROOT)

    config = UNIT.read_text()
    python = re.search(r"^Environment=KIOSK_PYTHON=(/\S+)$", config, re.M)
    user = re.search(r"^User=(\S+)$", config, re.M)
    if not python or not user:
        raise ValueError(
            "Cannot determine the installed robot account and interpreter."
        )
    if os.geteuid() == 0 or pwd.getpwuid(os.geteuid()).pw_name != user[1]:
        raise ValueError(f"Run this command as {user[1]} without sudo.")
    if sys.executable != python[1]:
        os.execv(
            python[1], [python[1], "-I", str(Path(__file__).resolve()), *sys.argv[1:]]
        )
    if not LOCK.is_file():
        raise ValueError(
            "Robot hardware lock unavailable. Check the installed runtime."
        )
    with motion_lock(LOCK):
        require_stopped()
        if args.action == "diagnose":
            battery.diagnose()
        elif args.action == "backup":
            learning.backup(learning.Gauge(), learning.ROOT)
        elif args.action == "calibrate":
            learning.calibrate(
                learning.Gauge(), learning.ROOT, args.reference_ma, args.reference_mv
            )
        elif args.action == "learn" and args.bench:
            with run_lock():
                learning.monitor(learning.Gauge(), learning.ROOT)
        elif args.action == "reflash":
            battery.reflash(
                battery.gauge_state(), firmware=args.firmware, dry_run=args.dry_run
            )


if __name__ == "__main__":
    try:
        main()
    except (EOFError, KeyboardInterrupt):
        sys.exit(
            "Interrupted. Check charger and load connections. Software cannot disconnect them."
        )
    except (
        OSError,
        ValueError,
        KeyError,
        RuntimeError,
        UpdateError,
        subprocess.SubprocessError,
    ) as exc:
        sys.exit(f"Battery operation failed. {exc}")
