"""Install the independently versioned robot service. Run during provisioning only."""

import grp
import hashlib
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
import urllib.request
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
# The installer is invoked with -I, which omits its directory from sys.path.
Progress = runpy.run_path(str(HERE / "progress.py"))["Progress"]
UV_WHEEL = "https://files.pythonhosted.org/packages/1c/b1/773dcd5ef4947a5bd7c183f1cc8afb9e761488ff1b48b46cb0d95bc5c8cf/uv-0.8.4-py3-none-manylinux_2_28_aarch64.whl"
UV_SHA256 = "e6fa3754a2b965dceecfce8c38cacf7cd6b76a2787b9e189cf33acdb64a7472a"


def bootstrap_uv(destination):
    """Install only the verified ARM64 executable, as the kiosk account."""
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as folder:
        wheel = Path(folder) / "uv.whl"
        with (
            urllib.request.urlopen(UV_WHEEL, timeout=60) as source,
            wheel.open("wb") as output,
        ):
            shutil.copyfileobj(source, output)
        with wheel.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != UV_SHA256:
                raise ValueError("The uv download failed SHA-256 verification.")
        binary = Path(folder) / "uv"
        with (
            zipfile.ZipFile(wheel) as archive,
            archive.open("uv-0.8.4.data/scripts/uv") as source,
            binary.open("wb") as output,
        ):
            shutil.copyfileobj(source, output)
        binary.chmod(0o755)
        binary.replace(destination)


def find_uv(home):
    tools = home / ".local/share/sourccey/tools/bin/uv"
    destination = home / ".local/share/sourccey/uv/bin/uv"
    candidates = [home / ".local/bin/uv", tools, destination]
    if installed := shutil.which("uv"):
        candidates.insert(0, Path(installed))
    for candidate in candidates:
        try:
            version = subprocess.check_output(
                [candidate, "--version"], text=True, timeout=5
            )
        except (OSError, subprocess.SubprocessError):
            continue
        match = re.match(r"uv (\d+)\.(\d+)\.(\d+)", version)
        if match and tuple(map(int, match.groups())) >= (0, 8, 4):
            return candidate
    bootstrap_uv(destination)
    return destination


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
    """Seed only missing preferences in the pinned event runtime's ledger."""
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


def ensure_imu(user, python):
    # Blinka selects its Pi-specific dependency at import time. uv pip check
    # alone misses it. Never let Blinka prompt to install packages as root.
    prefix = ["runuser", "-u", user, "--"]
    probe = [
        *prefix,
        python,
        "-I",
        "-c",
        "import gpiod, board, adafruit_lis3mdl, adafruit_lsm6ds.lsm6dsox",
    ]
    if (
        subprocess.run(
            probe, stdin=subprocess.DEVNULL, capture_output=True, timeout=30
        ).returncode
        == 0
    ):
        return
    uv = subprocess.check_output(
        [
            *prefix,
            "/usr/bin/python3",
            "-I",
            str(HERE / "runtime_setup.py"),
            "--find-uv",
        ],
        text=True,
        timeout=90,
    ).strip()
    print("Checking Pi IMU dependencies in the installed host environment.", flush=True)
    subprocess.run(
        [
            *prefix,
            uv,
            "pip",
            "install",
            "--python",
            python,
            "--no-deps",
            "gpiod==2.3.0",
        ],
        check=True,
    )
    subprocess.run(probe, stdin=subprocess.DEVNULL, check=True, timeout=30)
    subprocess.run([*prefix, uv, "pip", "check", "--python", python], check=True)


def check_arm_homing(bus_type, calibrator):
    """Exercise the shared standard/full homing path without opening a serial port."""
    from types import SimpleNamespace
    from unittest.mock import Mock, create_autospec

    for is_right, expected in ((False, 296), (True, -296)):
        bus = create_autospec(bus_type, instance=True)
        bus.motors = {
            "shoulder_lift": SimpleNamespace(id=8 if is_right else 2, model="sts3250")
        }
        bus.set_half_turn_homings.return_value = {"shoulder_lift": 0}
        bus.sync_read.return_value = {"shoulder_lift": 0}
        arm = SimpleNamespace(
            bus=bus,
            config=SimpleNamespace(orientation="right" if is_right else "left"),
            _save_calibration=Mock(),
            calibration_fpath="unused",
        )
        driver = calibrator(arm)
        low, high = (296, 4044) if is_right else (0, 3800)
        driver._load_default_calibration = Mock(
            return_value={"shoulder_lift": {"range_min": low, "range_max": high}}
        )
        result = driver.default_calibrate()
        bus.write.assert_called_with(
            "Homing_Offset", "shoulder_lift", expected, normalize=False
        )
        bus.write_calibration.assert_called_once_with(result)
        shoulder = result["shoulder_lift"]
        # Centering must preserve the physical endpoints and full travel span.
        # Allow one tick of slack if the ideal offset cannot be represented.
        if (
            shoulder.drive_mode != int(not is_right)
            or shoulder.range_max - shoulder.range_min != high - low
            or (shoulder.range_min + shoulder.homing_offset - low - expected) % 4096
            or (
                is_right
                and min(shoulder.range_min, 4095 - shoulder.range_max)
                < (4095 - (high - low)) // 2 - 1
            )
        ):
            raise RuntimeError("Incompatible Sourccey shoulder calibration")


def check_grippers():
    """Check packaged follower directions without constructing a hardware bus."""
    from lerobot_robot_sourccey.motors.gripper import gripper_mode

    for side in ("left", "right"):
        if gripper_mode(side, leader=False) != int(side == "right"):
            raise RuntimeError("Incompatible Sourccey gripper direction")


def check_runtime():
    from lerobot.motors.feetech.feetech import FeetechMotorsBus
    from lerobot_robot_sourccey.robots.sourccey import (
        host_control,
        host_runtime,
        servo_health,
        sourccey_host,
    )
    from lerobot_robot_sourccey.robots.sourccey_follower.sourccey_follower_calibrator import (
        SourcceyFollowerCalibrator,
    )

    for module, names in (
        (sourccey_host, ("Sourccey", "TelemetryMonitor")),
        (host_runtime, ("run_session", "hardware_lock")),
        (host_control, ("CommandSession", "RelayMailbox")),
        (servo_health, ("ServoProbe",)),
    ):
        for name in names:
            getattr(module, name)
    from lerobot_robot_sourccey.robots.protobuf.sourccey_protobuf import PROTOCOL_VERSION

    pb = sourccey_host.sourccey_pb2
    if (
        PROTOCOL_VERSION != 3
        or "expires_at_unix_ms" not in pb.SourcceyRobotAction.DESCRIPTOR.fields_by_name
        or "telemetry_json" not in pb.SourcceyRobotState.DESCRIPTOR.fields_by_name
    ):
        raise RuntimeError("Incompatible Sourccey robot protocol")
    check_grippers()
    check_arm_homing(FeetechMotorsBus, SourcceyFollowerCalibrator)


def install(user):
    progress = Progress(
        "/run/sourccey-kiosk-updater/status.json", "runtime", resume=True
    )
    progress.set("repairing_runtime", "Preparing the pinned robot runtime.")
    account = pwd.getpwnam(user)
    home = Path(account.pw_dir)
    if not re.fullmatch(r"/[a-zA-Z0-9_./-]+", str(home)):
        raise ValueError("Unsupported home directory")
    pins = (HERE / "robot/runtime.json").read_text()
    versions = json.loads(pins)
    root = home / ".local/share/sourccey"
    constraints = HERE / "robot/arm64.txt"
    env = (
        root / hashlib.sha256(pins.encode() + constraints.read_bytes()).hexdigest()[:16]
    )
    python = env / "bin/python"

    runpy.run_path(str(HERE / "hardware_setup.py"))["install"]()

    def as_user(*args, capture=False):
        return subprocess.run(
            [
                "runuser",
                "-u",
                user,
                "--",
                "env",
                "HOME=" + str(home),
                "PYNPUT_BACKEND=dummy",
                # LeRobot test images are LFS objects and are unnecessary on the robot.
                "GIT_LFS_SKIP_SMUDGE=1",
                *args,
            ],
            cwd=home,
            check=True,
            stdout=subprocess.PIPE if capture else None,
            text=True,
        )

    # New runuser processes pick up the hardware groups before the Pi import probe.
    groups = [
        g.gr_name
        for g in grp.getgrall()
        if g.gr_name in ("dialout", "gpio", "i2c", "spi", "video", "audio", "render")
    ]
    subprocess.run(["usermod", "-aG", ",".join(groups), user], check=True)
    if not python.exists() or not (env / ".installed").exists():
        uv = as_user(
            "/usr/bin/python3",
            "-I",
            Path(__file__).resolve(),
            "--find-uv",
            capture=True,
        ).stdout.strip()
        if not python.exists():
            as_user(uv, "venv", "--python", "3.12", env)
        requirements = [
            f"{package} @ git+https://github.com/vulcan-forge/{repo}.git@{versions[repo]}"
            for package, repo in [
                ("lerobot", "lerobot-vulcan"),
                ("lerobot-robot-sourccey[robot]", "lerobot-robot-sourccey"),
            ]
        ]
        progress.set(
            "repairing_runtime",
            "Installing the pinned LeRobot and Sourccey packages. This may take several minutes.",
        )
        as_user(
            uv,
            "pip",
            "install",
            "--python",
            python,
            "--torch-backend",
            "cpu",
            "--constraint",
            constraints,
            "gpiod",
            *requirements,
        )
        as_user(uv, "pip", "check", "--python", python)
    progress.set(
        "repairing_runtime", "Checking the installed robot runtime and dependencies."
    )
    ensure_imu(user, python)
    as_user(python, "-I", Path(__file__).resolve(), "--check-runtime")
    as_user("touch", env / ".installed")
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
    for name in ("manager.py", "station.py", "audio.py", "maintenance.py", "LICENSE"):
        install_file("/opt/sourccey-host/" + name, (HERE / "robot" / name).read_text())
    # Full setup retires the old kiosk-specific loop after installing the shared host.
    Path("/opt/sourccey-host/worker.py").unlink(missing_ok=True)
    install_file(
        "/etc/tmpfiles.d/sourccey.conf",
        "f /run/sourccey-motion.lock 0644 root root -\n",
    )
    subprocess.run(
        ["systemd-tmpfiles", "--create", "/etc/tmpfiles.d/sourccey.conf"], check=True
    )
    install_file(
        "/etc/logrotate.d/sourccey-host",
        "/var/log/sourccey-host/runtime.log {\n su root root\n size 2M\n rotate 3\n copytruncate\n missingok\n}\n",
    )
    install_file(
        "/etc/systemd/system/sourccey-host.service",
        (HERE / "systemd/sourccey-host.service").read_text(),
    )
    install_file(
        "/etc/systemd/system/sourccey-host.service.d/account.conf",
        f"[Service]\nUser={user}\nExecStart=\nExecStart={python} -u /opt/sourccey-host/manager.py\nEnvironment=KIOSK_PYTHON={python}\nEnvironment=PATH={env}/bin:/usr/local/bin:/usr/bin:/bin\n",
    )
    observation_profile = Path("/etc/sourccey-kiosk/observations.json")
    if not observation_profile.exists():
        install_file(observation_profile, '{"enabled": true}\n')
    setup_audio(user, home)
    install_file("/etc/sourccey-kiosk/runtime.json", pins)
    subprocess.run(["systemctl", "daemon-reload"], check=True)
    subprocess.run(["systemctl", "enable", "sourccey-host.service"], check=True)
    progress.set(
        "runtime_installed",
        "The pinned robot runtime is installed. Motor actions remain off.",
        pi_devices_configured=True,
    )


if __name__ == "__main__":
    if sys.argv[1:] == ["--check-runtime"]:
        check_runtime()
    elif sys.argv[1:] == ["--audio-defaults"]:
        if os.geteuid() == 0:
            raise SystemExit("Set audio preferences as the kiosk account.")
        os.umask(0o077)
        seed_audio_preferences(
            json.loads(Path("/etc/sourccey-kiosk/events.json").read_text()),
            Path(pwd.getpwuid(os.getuid()).pw_dir),
        )
    elif sys.argv[1:] == ["--find-uv"]:
        if os.geteuid() == 0:
            raise SystemExit("Resolve uv as the kiosk account.")
        print(find_uv(Path.home()))
    else:
        install(sys.argv[1])
