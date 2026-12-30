#!/usr/bin/env python3
"""Managed UI development on an installed robot. Never start or change its host."""

import argparse
import fcntl
import json
import os
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UNIT = "sourccey-kiosk-dev.service"
INSTALLED = "sourccey-kiosk.service"
CONTROL = Path("/run/sourccey-host/control")
INSTALLED_PINS = Path("/etc/sourccey-kiosk/runtime.json")
INSTALLED_BINARY = Path("/usr/bin/sourccey-kiosk")


class DevError(Exception):
    pass


def runtime():
    value = os.environ.get("XDG_RUNTIME_DIR")
    if not value:
        raise DevError("Run as the logged-in robot account with its user systemd session.")
    return Path(value) / "sourccey-kiosk-dev"


def systemctl(*args, check=True):
    return subprocess.run(
        ["systemctl", "--user", *args], check=check, capture_output=True, text=True,
    )


def active(unit):
    return systemctl("is-active", "--quiet", unit, check=False).returncode == 0


def host_status():
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(2)
        client.connect(str(CONTROL))
        client.sendall(b'{"op":"status"}\n')
        reply = json.loads(client.makefile("rb").readline(131072))
    if "error" in reply:
        raise DevError(reply["error"])
    return reply["data"]


def compatible(state, pins):
    if state.get("protocol") != 1:
        raise DevError("The installed host uses an unsupported kiosk protocol.")
    expected = pins.get("version")
    runtime = state.get("runtime", {})
    actual = runtime.get("version")
    if (
        pins.get("implementation") != "native"
        or pins.get("protocol_version") != 3
        or runtime.get("implementation") != "native"
        or not expected
        or actual != expected
    ):
        raise DevError(
            f"Runtime mismatch: checkout requires {expected}, host reports {str(actual)[:12]}. "
            "Use compatible UI source or explicitly commission a runtime upgrade. Dev mode never upgrades it."
        )


def preflight():
    if os.geteuid() == 0:
        raise DevError("Run development as the robot login account, without sudo.")
    runtime()
    if not INSTALLED_BINARY.is_file():
        raise DevError("Install a tagged kiosk release before using robot dev mode.")
    if not active("default.target"):
        raise DevError("The robot's user systemd session is unavailable.")
    pins = json.loads((ROOT / "deploy/robot/runtime.json").read_text())
    installed = json.loads(INSTALLED_PINS.read_text())
    if installed != pins:
        raise DevError("The checkout's runtime specifications differ from the installed release. Use compatible UI source.")
    compatible(host_status(), pins)
    masked = systemctl("is-enabled", INSTALLED, check=False).stdout.strip()
    if masked in ("masked", "masked-runtime"):
        raise DevError("The installed UI is already masked. Resolve that before starting dev mode.")
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.settimeout(0.3)
        if probe.connect_ex(("127.0.0.1", 1420)) == 0:
            raise DevError("Port 1420 is already in use. Stop the unmanaged dev preview before starting managed dev mode.")


def save(path, value):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(value, indent=2) + "\n")
    temporary.chmod(0o600)
    temporary.replace(path)


def read_lease():
    path = runtime() / "lease.json"
    return json.loads(path.read_text()) if path.exists() else None


def status():
    lease = read_lease()
    state = host_status()
    sample = state.get("sample", {})
    result = {
        "development": active(UNIT),
        "installed_ui_active": active(INSTALLED),
        "checkout": lease.get("checkout") if lease else None,
        "commit": lease.get("commit") if lease else None,
        "host_pid": sample.get("pid"),
        "actions_enabled": sample.get("control", {}).get("actions_enabled"),
        "control_owner": sample.get("control", {}).get("owner"),
        "host_runtime": state.get("runtime", {}),
    }
    ready = runtime() / "ready.json"
    result["dev_ui_loaded"] = False
    if lease and ready.exists():
        report = json.loads(ready.read_text())
        result["dev_ui_loaded"] = (
            report.get("invocation_id") == lease.get("invocation_id")
            and Path(f"/proc/{report.get('pid')}").exists()
        )
    return result


def environment():
    env = dict(os.environ)
    tools = ROOT / ".local/dev-tools/bin"
    env["PATH"] = str(tools) + ":" + str(Path.home() / ".cargo/bin") + ":" + env.get("PATH", "")
    env.update(
        SOURCCEY_KIOSK_DEV="1", RUSTUP_TOOLCHAIN="1.100.0", CARGO_BUILD_JOBS="1",
        CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0", NEXT_TELEMETRY_DISABLED="1",
    )
    return env


def worker():
    preflight()
    folder = runtime()
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    # This lock is outside RuntimeDirectory so service cleanup cannot unlink it.
    lock_path = folder.parent / "sourccey-kiosk-dev-owner.lock"
    with lock_path.open("a") as guard:
        fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
        state = host_status()
        lease = {
            "protocol": 1, "checkout": str(ROOT), "manager_pid": os.getpid(),
            "invocation_id": os.environ["INVOCATION_ID"], "started_at": time.time(),
            "commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
            "host_pid": state.get("sample", {}).get("pid"), "owns_mask": True,
        }
        save(folder / "lease.json", lease)
        # Masking does not stop the installed UI: it remains visible during compilation.
        # The compiled native dev app stops it just before acquiring the UI lock.
        systemctl("mask", "--runtime", INSTALLED)
        env = environment()
        bun = shutil.which("bun", path=env["PATH"])
        if not bun:
            raise DevError("Bun is unavailable. Install the repository's pinned development tools.")
        print("Building the dev UI. The installed robot host is reused without action requests.", flush=True)
        return subprocess.call(
            [bun, "run", "tauri", "dev", "--no-watch", "--config", "src-tauri/tauri.kiosk.conf.json"],
            cwd=ROOT, env=env,
        )


def restore():
    lease = read_lease()
    if not lease:
        return
    if lease.get("invocation_id") != os.environ.get("INVOCATION_ID"):
        raise DevError("Refusing cleanup of a different development session.")
    binary = Path(lease["checkout"]) / "src-tauri/target/debug/sourccey-kiosk"
    if binary.is_file():
        subprocess.run([str(binary), "--restore-screen"], env=environment(), check=False, timeout=10)
    if lease.get("owns_mask"):
        systemctl("unmask", "--runtime", INSTALLED)
    systemctl("start", INSTALLED)
    (runtime() / "lease.json").unlink(missing_ok=True)
    print("Restored the installed UI. The robot host and its action state were not changed.", flush=True)


def quoted_command(parts):
    # systemd command syntax, not a shell. Disable environment expansion with ':' too.
    return ":" + " ".join('"' + str(p).replace("\\", "\\\\").replace('"', '\\"').replace("%", "%%") + '"' for p in parts)


def start():
    if active(UNIT):
        lease = read_lease()
        if lease and lease.get("checkout") != str(ROOT):
            raise DevError("Another checkout owns dev mode. Stop it before switching source.")
        print("Development is already running; no second UI or host was started.")
        return
    preflight()
    env = environment()
    bun = shutil.which("bun", path=env["PATH"])
    node = shutil.which("node", path=env["PATH"])
    cargo = shutil.which("cargo", path=env["PATH"])
    if not all((bun, node, cargo)):
        raise DevError("Install Bun, Node 24 and Rust 1.100.0, or place tools in .local/dev-tools/bin.")
    wanted = json.loads((ROOT / "package.json").read_text())["packageManager"].split("@")[1]
    if subprocess.check_output([bun, "--version"], text=True).strip() != wanted:
        raise DevError(f"This checkout requires Bun {wanted}.")
    if int(subprocess.check_output([node, "--version"], text=True).strip().lstrip("v").split(".")[0]) < 22:
        raise DevError("Node 22 or newer is required; use Node 24 for robot development.")
    subprocess.run([cargo, "--version"], env=env, check=True, capture_output=True)
    if not env.get("DISPLAY"):
        raise DevError("No display selected. Run in the robot session or export DISPLAY and XAUTHORITY for SSH.")
    log = ROOT / ".local/dev/ui.log"
    log.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    command = [
        "systemd-run", "--user", "--collect", "--unit=" + UNIT,
        "--description=Sourccey managed development UI (installed host)",
        "--property=WorkingDirectory=" + str(ROOT),
        "--property=RuntimeDirectory=sourccey-kiosk-dev", "--property=RuntimeDirectoryMode=0700",
        "--property=KillMode=control-group", "--property=TimeoutStopSec=20", "--property=Nice=10",
        "--property=StandardOutput=append:" + str(log), "--property=StandardError=inherit",
        "--property=ExecStopPost=" + quoted_command([sys.executable, Path(__file__).resolve(), "_restore"]),
    ]
    for key in ("PATH", "DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"):
        if key in env:
            command.append("--setenv=" + key + "=" + env[key])
    command.extend([sys.executable, str(Path(__file__).resolve()), "_run"])
    subprocess.run(command, check=True)
    print(f"Development started. Log: {log}\nUse bun run robot:dev:status; stop with bun run robot:dev:stop.")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("start", "stop", "status", "_run", "_restore"))
    args = parser.parse_args(argv)
    try:
        if args.operation == "start":
            start()
        elif args.operation == "stop":
            if not active(UNIT) and not read_lease():
                print("No managed development session is running.")
            else:
                systemctl("stop", UNIT)
                print("Development stopped; the installed UI was restored.")
        elif args.operation == "status":
            print(json.dumps(status(), indent=2))
        elif args.operation == "_run":
            return worker()
        else:
            restore()
        return 0
    except (OSError, ValueError, KeyError, subprocess.SubprocessError, DevError) as exc:
        print("robot dev: " + str(exc), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
