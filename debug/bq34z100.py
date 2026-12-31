#!/usr/bin/env python3
"""GoldenMate 4S bench tools. No programming by default. See docs/battery.md."""

import argparse
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "setup"))
sys.path.insert(0, str(ROOT / "debug"))
import battery as cli
from bq import configure_bq34z100 as configure, flash_bq34z100 as flash

# Same reviewed artifacts as the Python kiosk prior to the native migration.
DIGESTS = {
    "df": "ae913f11641c178d9a5af4de4e15bd536638c73820994d15acd3e55d25116192",
    "bq": "f2d89a65c2fd93421c3eaf5c0405026e3cb5038293815f8ef641034f8a499fa2",
}


def image_bytes(profile):
    data = flash.DEFAULT_PROFILE_FILES[profile].read_bytes()
    if hashlib.sha256(data).hexdigest() != DIGESTS[profile]:
        raise ValueError("GoldenMate image checksum mismatch. No programming attempted.")
    return data


def confirm(action, before):
    if before not in cli.battery.FACTORY:
        raise ValueError("Preserving the existing gauge. Only a verified factory profile is eligible.")
    if not sys.stdin.isatty():
        raise ValueError("Use an attended bench terminal.")
    phrase = f"{action} GoldenMate 4S 10Ah"
    if input(f"Confirm the fitted pack, board and independent bench power. Type {phrase!r}: ") != phrase:
        raise ValueError("Cancelled.")
    cli.require_stopped()
    if cli.battery.gauge_state() != before:
        raise ValueError("Gauge changed during confirmation.")


def flash_profile(profile, apply):
    # Parse and execute exactly the same pinned bytes even if the checkout changes.
    data = image_bytes(profile)
    with tempfile.TemporaryDirectory() as tmp:
        image = Path(tmp) / flash.DEFAULT_PROFILE_FILES[profile].name
        image.write_bytes(data)
        stats = flash.run_flashstream_file(fs_file=image, dry_run=True, strict_compare=True, progress_every=0)
        print(f"Verified {profile} image. {stats.writes} writes, {stats.compares} compares, {stats.delays} delays.")
        if not apply:
            print("Dry run only. No I2C access.")
            return
        with cli.exclusive_gauge():
            confirm(f"flash {profile}", cli.battery.gauge_state())
            flash.run_flashstream_file(fs_file=image, dry_run=False, strict_compare=True)
            if cli.battery.gauge_state() != cli.battery.LEARNED:
                raise RuntimeError("Post-flash verification failed. Keep the host stopped for inspection.")
            print("Verified chemistry 0x4203 and learned status 0x06.")


def setup_profile(apply):
    with cli.exclusive_gauge():
        before = cli.battery.gauge_state()
        gauge = configure.BQ34Z100R2(1, cli.battery.ADDRESS)
        args = configure.build_parser().parse_args(["--no-default-unseal", "--dry-run", "setup-4s-lifepo4"])
        configure.cmd_setup_4s_lifepo4(gauge, args)
        if apply:
            confirm("configure", before)
            args.dry_run = False
            configure.cmd_setup_4s_lifepo4(gauge, args)
            cli.battery.gauge_state()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("status", "diagnose", "backup"):
        commands.add_parser(name)
    for name in ("configure", "flash"):
        sub = commands.add_parser(name, allow_abbrev=False)
        if name == "flash":
            sub.add_argument("--profile", choices=DIGESTS, required=True, help="df = data, bq = firmware")
        mode = sub.add_mutually_exclusive_group()
        mode.add_argument("--dry-run", action="store_true", help="Default")
        mode.add_argument("--apply", action="store_true", help="Attended factory bench only")
    args = parser.parse_args(argv)
    if args.command == "flash":
        flash_profile(args.profile, args.apply)
    elif args.command == "configure":
        setup_profile(args.apply)
    else:
        cli.main([args.command])


if __name__ == "__main__":
    try:
        main()
    except (ValueError, RuntimeError, OSError, ImportError, EOFError, cli.UpdateError,
            subprocess.SubprocessError, flash.FlashstreamError) as exc:
        sys.exit(f"Gauge operation stopped. {exc}")
