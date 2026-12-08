"""Install the independently versioned robot service. Run during provisioning only."""

import grp
import hashlib
import json
import pwd
import re
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def install_file(dest, content, mode=0o644):
    path = Path(dest)
    path.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
    path.write_text(content)
    path.chmod(mode)


def install(user):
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

    def as_user(*args):
        subprocess.run(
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
        )

    subprocess.run(
        [
            "apt-get",
            "install",
            "-y",
            "python3-venv",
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
        as_user("python3", "-m", "venv", root / "tools")
        as_user(root / "tools/bin/pip", "install", "uv==0.8.4")
        uv = root / "tools/bin/uv"
        if not python.exists():
            as_user(uv, "venv", "--python", "3.12", env)
        requirements = [
            f"{package} @ git+https://github.com/vulcan-forge/{repo}.git@{versions[repo]}"
            for package, repo in [
                ("lerobot", "lerobot-vulcan"),
                ("lerobot-robot-sourccey[robot]", "lerobot-robot-sourccey"),
            ]
        ]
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
            *requirements,
        )
        as_user(uv, "pip", "check", "--python", python)
    as_user(
        python,
        "-c",
        "from lerobot_robot_sourccey.robots.sourccey.sourccey_host import Sourccey, sourccey_pb2, TelemetryMonitor; from lerobot_robot_sourccey.robots.sourccey.sourccey_client import SourcceyClient; assert 'expires_at_unix_ms' in sourccey_pb2.SourcceyRobotAction.DESCRIPTOR.fields_by_name and 'telemetry_json' in sourccey_pb2.SourcceyRobotState.DESCRIPTOR.fields_by_name",
    )
    as_user("touch", env / ".installed")
    groups = [
        g.gr_name
        for g in grp.getgrall()
        if g.gr_name in ("dialout", "gpio", "i2c", "spi", "video", "audio", "render")
    ]
    subprocess.run(["usermod", "-aG", ",".join(groups), user], check=True)
    for interface in ("i2c", "spi"):
        if shutil.which("raspi-config"):
            subprocess.run(
                ["raspi-config", "nonint", "do_" + interface, "0"], check=True
            )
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
    for name in ("manager.py", "worker.py", "station.py", "LICENSE"):
        install_file("/opt/sourccey-host/" + name, (HERE / "robot" / name).read_text())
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
    install_file("/etc/sourccey-kiosk/runtime.json", pins)
    subprocess.run(["systemctl", "daemon-reload"], check=True)
    subprocess.run(["systemctl", "enable", "sourccey-host.service"], check=True)


if __name__ == "__main__":
    install(sys.argv[1])
