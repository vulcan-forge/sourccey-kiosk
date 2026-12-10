"""Local systemd host supervisor. Only one hardware operation can own the lock."""

import dataclasses
import fcntl
import functools
import importlib.metadata
import json
import os
import runpy
import secrets
import signal
import socket
import socketserver
import subprocess
import sys
import threading
import time
from pathlib import Path

from station import credentials, device_id, system_info

RUN = Path("/run/sourccey-host")
LOCK = Path("/run/sourccey-motion.lock")
MAGIC = "SOURCCEY_DISCOVER_V1"
MODULE = "lerobot_robot_sourccey.robots.sourccey."
JOBS = {
    "observe": ["-m", MODULE + "sourccey_host", "--mode", "observe", "--events-config", "/etc/sourccey-kiosk/events.json"],
    "local": ["-m", MODULE + "sourccey_host", "--mode", "local"],
    "calibrate": ["-m", MODULE + "calibrate"],
    "full": ["-m", MODULE + "calibrate", "--full-reset", "--yes"],
    "untorque": ["-m", MODULE + "modules.torque.untorque", "--id=sourccey"],
}

JOBS["remote"] = JOBS["observe"]


@functools.lru_cache(maxsize=1)
def runtime_identity():
    try:
        package = importlib.metadata.distribution("lerobot-robot-sourccey")
        source = json.loads(package.read_text("direct_url.json") or "{}")
        return {
            "version": package.version,
            "commit": source.get("vcs_info", {}).get("commit_id"),
        }
    except (importlib.metadata.PackageNotFoundError, ValueError):
        return {}


class Supervisor:
    def __init__(self):
        self.process = None
        self.mode = "idle"
        self.message = "Choose a control mode."
        self.session = None
        self.sequence = -1
        self.stopping = False
        self.epoch = secrets.token_hex(16)
        self.idle_battery = None
        self.sampled = 0.0
        self.guard = threading.RLock()
        self.observation_host = False
        self.transition = 0.0
        self.control_request = None
        self.next_observe = time.monotonic() + 3
        try:
            self.auto_observe = json.loads(Path("/etc/sourccey-kiosk/observations.json").read_text()).get("enabled") is True
        except (OSError, ValueError):
            self.auto_observe = False

    def refresh(self):
        if self.process is None or self.process.poll() is None:
            return
        result = self.process.returncode
        self.message = (
            ("Stopped." if self.stopping else f"{self.mode.capitalize()} finished.")
            if result == 0
            else f"{self.mode.capitalize()} exited ({result}). Check logs before restarting."
        )
        self.process = None
        self.mode = "idle"
        self.stopping = False
        self.session = None
        self.channel.close()
        self.lock.close()

    def status(self):
        self.refresh()
        sample = (
            {"battery": self.idle_battery}
            if not self.process and time.monotonic() - self.sampled < 15
            else {}
        )
        if self.process and not self.stopping:
            try:
                value = json.loads((RUN / "sample").read_text())
                if (
                    value["pid"] == self.process.pid
                    and 0 <= time.monotonic() - value["at"] < 2
                ):
                    sample = value
                    control = value.get("control", {})
                    if self.observation_host and (
                        not self.transition or control.get("request_id") == self.control_request
                    ):
                        enabled = control.get("actions_enabled", False)
                        actual = "remote" if enabled else "observe"
                        if self.mode != actual:
                            self.mode = actual
                            self.epoch = secrets.token_hex(16)
                        self.message = value.get("control", {}).get("error", "")
                        self.transition = 0.0
            except (OSError, ValueError, KeyError):
                pass
        return dict(
            protocol=1,
            runtime=runtime_identity(),
            epoch=self.epoch,
            mode=self.mode,
            stopping=self.stopping,
            message=self.message,
            sample=sample,
        )

    def request_actions(self, enabled):
        request_id = secrets.token_hex(16)
        self.channel.send(json.dumps({"actions": enabled, "request_id": request_id}).encode())
        self.control_request = request_id
        self.transition = time.monotonic()

    def start(self, mode):
        if self.process:
            raise ValueError("Stop the current operation first.")
        lock = LOCK.open("rb")
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            (RUN / "sample").unlink(missing_ok=True)
            if Path("/run/sourccey-kiosk-updater/maintenance.json").exists():
                permit = json.loads(
                    Path("/run/sourccey-kiosk-updater/maintenance.json").read_text()
                )
                if permit["expires_at"] > time.time():
                    raise ValueError("Update maintenance is active.")
            parent, child = socket.socketpair(socket.AF_UNIX, socket.SOCK_DGRAM)
            with child:
                env = dict(
                    os.environ,
                    VULCAN_DEVICE_CREDENTIALS_PATH=str(credentials()),
                    SOURCCEY_CLOUD_CREDENTIALS_PATH=str(credentials()),
                )
                command = list(JOBS[mode])
                if mode in ("local", "remote", "observe"):
                    command += [
                        "--control-fd",
                        str(child.fileno()),
                        "--lock-fd",
                        str(lock.fileno()),
                        "--status-path",
                        str(RUN / "sample"),
                    ]
                self.process = subprocess.Popen(
                    [os.environ["KIOSK_PYTHON"], "-u", *command],
                    cwd=RUN,
                    env=env,
                    stdin=subprocess.DEVNULL,
                    pass_fds=(child.fileno(), lock.fileno()),
                )
        except Exception:
            lock.close()
            raise
        self.lock = lock
        self.channel = parent
        self.channel.setblocking(False)
        self.epoch = secrets.token_hex(16)
        self.idle_battery = None
        self.mode = mode
        self.observation_host = mode in ("observe", "remote")
        self.transition = 0.0
        self.control_request = None
        if mode == "remote":
            self.request_actions(True)
        self.sequence = -1
        self.session = secrets.token_hex(16)
        self.message = (
            "Waiting for hardware."
            if mode in ("local", "remote", "observe")
            else "Operation in progress. See logs for details."
        )
        return self.session

    def tick(self):
        self.refresh()
        if self.auto_observe and not self.process and time.monotonic() >= self.next_observe:
            self.next_observe = time.monotonic() + 30
            try:
                self.start("observe")
            except (OSError, ValueError):
                self.message = "Observation startup unavailable. Check service logs."

    def handle(self, request):
        with self.guard:
            state = self.status()
            op = request["op"]
            if op == "status":
                return state
            if op == "disarm" and self.observation_host and self.process:
                self.session = None
                self.request_actions(False)
                self.mode = "disarming"
                self.epoch = secrets.token_hex(16)
                return {}
            if op == "stop":
                self.auto_observe = False
                self.epoch = secrets.token_hex(16)
                if self.process and not self.stopping:
                    self.session = None
                    self.stopping = True
                    self.message = "Stopping. Waiting for hardware release."
                    self.process.send_signal(
                        signal.SIGINT
                        if self.mode in ("calibrate", "full", "untorque")
                        else signal.SIGTERM
                    )
                return {}
            if op in JOBS:
                if request.get("epoch") != self.epoch:
                    raise ValueError("Session changed. Confirm again.")
                if request.get("confirmed") is not True:
                    raise ValueError("Confirm this operation.")
                if op == "remote" and self.mode == "observe" and self.process and not self.transition:
                    self.session = secrets.token_hex(16)
                    self.sequence = -1
                    self.request_actions(True)
                    self.mode = "remote"
                    self.epoch = secrets.token_hex(16)
                    return {"session": self.session}
                return {"session": self.start(op)}
            if (
                op != "drive"
                or self.mode not in ("local", "remote")
                or self.stopping
                or self.transition
                or not self.session
                or request.get("session") != self.session
                or not state["sample"]
            ):
                raise ValueError("Stop and start actions again to use touchscreen control.")
            if self.mode == "remote":
                control = state["sample"].get("control", {})
                if not control.get("actions_enabled"):
                    raise ValueError("Actions are not enabled.")
                if control.get("owner") not in (None, "kiosk"):
                    raise ValueError("Workstation owns control. Stop and start actions to switch.")
            seq = request["seq"]
            key = request["key"]
            stamp = request["time"]
            if (
                type(seq) is not int
                or type(request.get("press")) is not int
                or request["press"] < 1
                or request.get("speed") not in (0, 1, 2)
                or seq <= self.sequence
                or key not in ("", "w", "a", "s", "d", "q", "e", "z", "x", "wa", "wd", "sa", "sd")
                or not -50 <= time.time() * 1000 - stamp < 300
            ):
                raise ValueError("Expired or invalid drive input.")
            self.sequence = seq
            self.channel.send(
                json.dumps(
                    [
                        key,
                        time.monotonic() + (300 - (time.time() * 1000 - stamp)) / 1000,
                        request["press"],
                        request["speed"],
                        request.get("begin") is True,
                    ]
                ).encode()
            )
            return {}


manager = Supervisor()


class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        self.connection.settimeout(0.5)
        try:
            result = {"data": manager.handle(json.loads(self.rfile.readline(4096)))}
        except ValueError as exc:
            result = {"error": str(exc)}
        except Exception:
            result = {
                "error": "Robot request failed. Check service logs and maintenance state."
            }
        self.wfile.write(json.dumps(result, allow_nan=False).encode() + b"\n")


def idle_battery():
    # Load the pinned standalone reader without importing cameras or torch.
    module = importlib.metadata.distribution("lerobot-robot-sourccey").locate_file(
        "lerobot_robot_sourccey/battery/battery.py"
    )
    read = runpy.run_path(str(module))["get_battery_data"]
    while True:
        with manager.guard:
            if not manager.process:
                try:
                    with LOCK.open("rb") as lock:
                        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        value = dataclasses.asdict(read())
                        manager.idle_battery = (
                            value
                            if not value.get("error") and value["voltage"] > 0
                            else None
                        )
                        manager.sampled = time.monotonic()
                except Exception:
                    manager.idle_battery = None
        time.sleep(8)


def discovery():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.bind(("", 42111))
        while True:
            data, peer = udp.recvfrom(1024)
            if data.strip() != MAGIC.encode():
                continue
            with manager.guard:
                state = manager.status()
            sample = state["sample"]
            payload = dict(
                discovery_magic=MAGIC,
                protocol="sourccey-lan/v1",
                id=device_id(),
                name="Sourccey",
                model="Sourccey",
                robot_type="sourccey",
                host_running=state["mode"] in ("remote", "observe") and bool(sample),
                actions_enabled=state["mode"] == "remote" and bool(sample.get("control", {}).get("actions_enabled")),
                command_port=5555,
                observation_port=5556,
                battery_data=sample.get("battery"),
                thermal_data=system_info()["thermal"],
            )
            try:
                udp.sendto(json.dumps(payload).encode(), peer)
            except OSError:
                continue


if __name__ == "__main__":
    with open("/var/log/sourccey-host/runtime.log", "a") as logs:
        os.dup2(logs.fileno(), 1)
        os.dup2(logs.fileno(), 2)
    threading.Thread(target=idle_battery, daemon=True).start()
    path = RUN / "control"
    path.unlink(missing_ok=True)
    threading.Thread(target=discovery, daemon=True).start()
    from audio import serve as serve_audio
    threading.Thread(target=serve_audio, args=(manager, RUN / "audio-control"), daemon=True).start()
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    try:
        with socketserver.UnixStreamServer(str(path), Handler) as server:
            server.timeout = 0.25
            while True:
                server.handle_request()
                with manager.guard:
                    manager.tick()
    finally:
        manager.handle({"op": "stop"})
        if manager.process:
            manager.process.wait(timeout=12)
