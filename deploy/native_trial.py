"""Temporary Pi trial for an already provisioned kiosk. No pip or build on the Pi."""
import argparse
import contextlib
import hashlib
import json
import os
import platform
import shutil
import socket
import subprocess
import time
from pathlib import Path

UNIT = "sourccey-host.service"
DROP = Path("/run/systemd/system/sourccey-host.service.d/90-native-trial.conf")
HOST = Path("/opt/sourccey-host/sourccey-host-trial")
CONTROL = "/run/sourccey-host/control"


def call(*args, capture=False):
    return subprocess.run(
        args, check=True, text=True, capture_output=capture, timeout=35
    ).stdout


def status():
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(1)
        client.connect(CONTROL)
        client.sendall(b'{"op":"status"}\n')
        with client.makefile("rb") as src:
            return json.loads(src.readline(131072))["data"]


def idle(state):
    if state.get("stopping") or state.get("mode") not in ("observe", "idle"):
        return False
    if (state.get("maintenance") or {}).get("result") == "running":
        return False
    if state.get("maintenance_starting"):
        return False
    control = state.get("sample", {}).get("control", {})
    if control.get("actions_enabled") or control.get("owner") or control.get("drivers"):
        return False
    return state["mode"] == "idle" or control.get("actions_enabled") is False


def preflight(folder):
    if platform.machine() not in ("arm64", "aarch64"):
        raise RuntimeError("Use 64-bit Raspberry Pi OS.")
    account = call("systemctl", "show", UNIT, "-p", "User", "--value", capture=True).strip()
    if not account or account in ("root", "0"):
        raise RuntimeError("Missing provisioned kiosk account.")
    import pwd

    home = Path(pwd.getpwnam(account).pw_dir)
    identity = home / ".config/sourccey-kiosk/device-id.json"
    if not identity.is_file() or not isinstance(json.loads(identity.read_text()), str):
        raise RuntimeError("Start the original kiosk once to establish the robot identity.")
    if not Path("/run/sourccey-motion.lock").is_file():
        raise RuntimeError("Missing provisioned hardware lock.")
    if Path("/run/sourccey-kiosk-updater/maintenance.json").exists():
        raise RuntimeError("Update maintenance pending.")
    src = folder / "sourccey-host"
    expected = (folder / "SHA256SUMS").read_text().split()[0]
    if hashlib.sha256(src.read_bytes()).hexdigest() != expected:
        raise RuntimeError("Unexpected binary digest.")
    return account, src


def restart():
    call("systemctl", "daemon-reload")
    call("systemctl", "restart", UNIT)


def rollback():
    if DROP.exists():
        DROP.unlink()
        restart()
        print("Restored the previous host. Verify status on the touchscreen.")


def trial(folder, lan):
    if DROP.exists():
        raise RuntimeError("Trial already installed. Roll back before replacing it.")
    account, src = preflight(folder)
    if not idle(status()):
        raise RuntimeError("Stop all motion and maintenance on the kiosk first.")
    migration = folder / "migrate_profile.py"
    if not migration.is_file():
        raise RuntimeError("Missing profile migration helper")
    call("runuser", "-u", account, "--", "/usr/bin/python3", "-I", str(migration))
    tmp = HOST.with_suffix(".trial")
    with tmp.open("xb") as out, src.open("rb") as inp:
        shutil.copyfileobj(inp, out)
    try:
        tmp.chmod(0o755)
        call("runuser", "-u", account, "--", str(tmp), "--self-test")
        if not idle(status()):
            raise RuntimeError("The current robot session changed.")
        tmp.replace(HOST)
    finally:
        tmp.unlink(missing_ok=True)
    DROP.parent.mkdir(parents=True, exist_ok=True)
    config = (
        "[Service]\nExecStart=\nEnvironmentFile=\n"
        f"ExecStart={HOST} --standalone\n"
        "UnsetEnvironment=SOURCCEY_NATIVE_GPIOCHIP SOURCCEY_NATIVE_MAINTENANCE SOURCCEY_NATIVE_LAN_CONTROL SOURCCEY_NATIVE_RELAY\n"
        f"Environment=SOURCCEY_NATIVE_LAN={int(lan)}\n"
    )
    with DROP.open("x") as file:
        file.write(config)
    try:
        restart()
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            with contextlib.suppress(OSError, KeyError, ValueError):
                state = status()
                if state.get("runtime", {}).get("implementation") == "native" and idle(state):
                    sample = state.get("sample", {})
                    if sample.get("control", {}).get("actions_enabled") is False:
                        print("Native service is responding with motion disabled.")
                        print("This checks service health only. Inspect hardware on the touchscreen.")
                        return
            time.sleep(0.2)
        raise RuntimeError("Native host health check timed out.")
    except BaseException:
        rollback()
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["trial", "rollback", "status"])
    parser.add_argument("--studio-lan", action="store_true", help="Stream live cameras on an isolated trusted LAN")
    args = parser.parse_args()
    if os.geteuid() != 0:
        parser.error("Run as root on the provisioned Pi.")
    if args.action == "trial":
        trial(Path(__file__).resolve().parent, args.studio_lan)
    elif args.action == "rollback":
        if DROP.exists():
            try:
                state = status()
            except (OSError, ValueError, KeyError):
                state = None
            if state is not None and not idle(state):
                parser.error("Stop all motion and maintenance first.")
            rollback()
    else:
        state = status()
        sample = state.get("sample", {})
        print(json.dumps({"mode": state.get("mode"), "runtime": state.get("runtime"),
                          "control": sample.get("control"), "cameras": sample.get("cameras"),
                          "motors": sample.get("motors"), "imu": sample.get("imu"),
                          "lidar": sample.get("lidar"), "battery": sample.get("battery")}, indent=2))


if __name__ == "__main__":
    main()
