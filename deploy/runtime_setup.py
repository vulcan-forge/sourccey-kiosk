"""Install the independently versioned robot service. Run during provisioning only."""

import grp
import hashlib
import json
import os
import pwd
import re
import runpy
import shutil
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
    # Migrate only the untouched kiosk profile. Leave custom policies alone.
    exists = path.exists()
    if exists and json.loads(path.read_text()) != default:
        return
    try:
        cards = list(proc.glob("card[0-9]*/usbid"))
        if len(cards) == 1 and cards[0].read_text().strip() == "0c76:1203":
            card = (cards[0].parent / "id").read_text().strip()
            if re.fullmatch(r"[A-Za-z_][A-Za-z_0-9]*", card):
                default["speaker_devices"]["speaker"] = f"plughw:CARD={card},DEV=0"
                default.update(mixer_card=card, mixer_control="Speaker")
    except OSError:
        pass
    if not exists or "mixer_card" in default:
        install_file(path, json.dumps(default, indent=2) + "\n")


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

    subprocess.run(
        [
            "apt-get",
            "install",
            "-y",
            "git",
            "ca-certificates",
            "swig",
            "linux-libc-dev",
            "build-essential",
            "libgpiod2"
            if "bookworm" in Path("/etc/os-release").read_text()
            else "libgpiod3",
            "alsa-utils",
            "espeak-ng",
            "ffmpeg",
            "logrotate",
        ],
        check=True,
    )
    if not (env / ".installed").exists():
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
    as_user(
        python,
        "-c",
        "import gpiod; from lerobot_robot_sourccey.robots.sourccey.sourccey_host import Sourccey, sourccey_pb2, TelemetryMonitor; from lerobot_robot_sourccey.robots.sourccey.host_runtime import run_session, hardware_lock; from lerobot_robot_sourccey.robots.sourccey.host_control import CommandSession, RelayMailbox; from lerobot_robot_sourccey.robots.sourccey.servo_health import ServoProbe; assert 'expires_at_unix_ms' in sourccey_pb2.SourcceyRobotAction.DESCRIPTOR.fields_by_name and 'telemetry_json' in sourccey_pb2.SourcceyRobotState.DESCRIPTOR.fields_by_name",
    )
    as_user("touch", env / ".installed")
    groups = [
        g.gr_name
        for g in grp.getgrall()
        if g.gr_name in ("dialout", "gpio", "i2c", "spi", "video", "audio", "render")
    ]
    subprocess.run(["usermod", "-aG", ",".join(groups), user], check=True)
    rules = Path("/etc/udev/rules.d/99-robot-hardware-ports.rules")
    content = (HERE / "robot" / rules.name).read_text()
    for other in rules.parent.glob("*.rules"):
        if other == rules:
            continue
        aliases = set(re.findall(r'SYMLINK\+="([^"]+)"', content))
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
    for name in ("manager.py", "station.py", "audio.py", "LICENSE"):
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
    audio_profile = Path("/etc/sourccey-kiosk/events.json")
    configure_audio(audio_profile, home)
    install_file("/etc/sourccey-kiosk/runtime.json", pins)
    subprocess.run(["systemctl", "daemon-reload"], check=True)
    subprocess.run(["systemctl", "enable", "sourccey-host.service"], check=True)
    progress.set(
        "runtime_installed",
        "The pinned robot runtime is installed. Motor actions remain off.",
    )


if __name__ == "__main__":
    if sys.argv[1:] == ["--find-uv"]:
        if os.geteuid() == 0:
            raise SystemExit("Resolve uv as the kiosk account.")
        print(find_uv(Path.home()))
    else:
        install(sys.argv[1])
