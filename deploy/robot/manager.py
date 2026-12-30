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

from maintenance import MOTION, SECTIONS
from station import credentials, device_id, kiosk_version, thermal_info, pairing_peer

RUN = Path("/run/sourccey-host")
LOCK = Path("/run/sourccey-motion.lock")
MAGIC = "SOURCCEY_DISCOVER_V1"
MODULE = "lerobot_robot_sourccey.robots.sourccey."
MAINTENANCE = ("calibrate", "full", "qa")
JOBS = {
    "observe": ["-m", MODULE + "sourccey_host", "--mode", "observe", "--events-config", "/etc/sourccey-kiosk/events.json"],
    "local": ["-m", MODULE + "sourccey_host", "--mode", "local"],
    **{job: [str(Path(__file__).with_name("maintenance.py")), job] for job in MAINTENANCE},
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
        self.pair_prompt = None
        self.pair_until = 0.0
        self.message = "Choose a control mode."
        self.session = None
        self.sequence = -1
        self.stopping = False
        self.epoch = secrets.token_hex(16)
        self.idle_battery = None
        self.sampled = 0.0
        self.guard = threading.RLock()
        self.maintenance = None
        self.qa_results = {}
        self.preview = {}
        self.pulse_deadline = 0.0
        self.job_deadline = 0.0
        self.armed = False
        self.pending_job = None
        self.awaiting_sample = False
        self.resume_observations = False
        self.observation_host = False
        self.transition = 0.0
        self.control_request = None
        self.next_observe = time.monotonic() + 3
        try:
            self.auto_observe = json.loads(Path("/etc/sourccey-kiosk/observations.json").read_text()).get("enabled") is True
        except (OSError, ValueError):
            self.auto_observe = False

    def refresh(self):
        if self.pending_job and self.expired():
            self.maintenance["error"] = "Screen disconnected or observation shutdown timed out."
            self.stop()
        if self.process is None:
            return
        result = self.process.poll()
        if self.mode in MAINTENANCE and self.maintenance is not None:
            while True:
                try:
                    packet = self.channel.recv(65536)
                except BlockingIOError:
                    break
                if not packet:
                    break
                update = json.loads(packet)
                if self.mode == "qa" and update.get("section") in SECTIONS:
                    name = update["section"]
                    self.qa_results[name] = dict(result=update["outcome"], reason=update.get("reason", ""))
                if update["stage"]:
                    stage = update["stage"]
                    if self.maintenance["stage"] != stage:
                        history = self.maintenance.setdefault("history", [])
                        history.append(stage)
                        del history[:-128]
                    self.maintenance["stage"] = stage
                    self.maintenance["detail"] = update.get("detail", "")
                # A single in-memory preview belongs only to the leased QA screen.
                self.preview = {key: update[key] for key in ("image", "points") if key in update} if self.mode == "qa" else {}
                if self.preview:
                    self.preview["stage"] = update["stage"]
                if update["error"]:
                    self.maintenance["error"] = update["error"]
            if result is None and not self.stopping and self.expired():
                self.maintenance["error"] = "Screen disconnected or operation timed out."
                self.stop()
            if result is not None:
                self.preview = {}
                success = result == 0 and self.maintenance["stage"] == "Complete"
                self.maintenance["result"] = (
                    "cancelled" if self.stopping else "passed" if success else "failed"
                )
                if self.mode == "qa":
                    self.finish_sections()
        if result is None:
            return
        if self.stopping:
            self.message = "Stopped."
        elif result == 0:
            self.message = f"{self.mode.capitalize()} finished."
        else:
            self.message = f"{self.mode.capitalize()} exited ({result}). Check logs before restarting."
        self.process = None
        self.mode = "idle"
        self.stopping = False
        if not self.pending_job:
            self.session = None
        self.channel.close()
        self.lock.close()

    def begin_sections(self, section):
        self.maintenance["section"] = section
        if section is None:
            self.qa_results.clear()
        else:
            self.qa_results[section] = dict(result="running")

    def finish_sections(self):
        outcome = self.maintenance["result"]
        section = self.maintenance.get("section")
        for name, entry in self.qa_results.items():
            if entry["result"] == "running" or (name == section and outcome != "passed"):
                self.qa_results[name] = dict(result=outcome if outcome != "passed" else "unknown",
                                             reason=self.maintenance.get("error", ""))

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
            pair_prompt=self.pair_prompt if time.monotonic() < self.pair_until and self.can_prompt(sample) else None,
            maintenance=self.maintenance,
            qa_sections=SECTIONS,
            qa_results=self.qa_results.copy(),
            maintenance_available=True,
            maintenance_handoff=True,
            maintenance_starting=bool(
                self.mode == "observe" and self.process and not self.stopping
                and self.maintenance and self.maintenance["result"] == "passed"
                and not self.transition and self.control_request is None and not sample
            ),
            runtime=runtime_identity(),
            epoch=self.epoch,
            mode=self.mode,
            stopping=self.stopping,
            message=self.message,
            sample=sample,
        )

    def can_prompt(self, sample):
        if self.stopping or self.transition or (self.maintenance or {}).get("result") == "running":
            return False
        control = sample.get("control") or {}
        return self.mode == "idle" or (
            self.mode == "observe" and control.get("actions_enabled") is False
            and control.get("owner") is None
        )

    def request_actions(self, enabled, studio_parts=None):
        request_id = secrets.token_hex(16)
        packet = {"actions": enabled, "request_id": request_id}
        if studio_parts is not None:
            packet["studio_parts"] = studio_parts
        self.channel.send(json.dumps(packet).encode())
        self.control_request = request_id
        self.transition = time.monotonic()

    def start(self, mode, section=None):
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
                if mode in MAINTENANCE:
                    command.append(str(child.fileno()))
                    if section is not None:
                        command.append(section)
                if mode in ("local", "remote", "observe"):
                    env["VULCAN_DEVICE_ID"] = device_id()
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
        if mode != "observe":
            self.maintenance = None
        if mode in MAINTENANCE:
            self.auto_observe = False
            self.preview = {}
            self.armed = False
            self.maintenance = dict(job=mode, stage="Preparing hardware", result="running", error="")
            if mode == "qa":
                self.begin_sections(section)
            self.pulse_deadline = time.monotonic() + 1.5
            self.job_deadline = time.monotonic() + (600 if mode in ("qa", "full") else 120)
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

    def expired(self):
        return time.monotonic() >= min(self.pulse_deadline, self.job_deadline)

    def prepare_maintenance(self, job, state, section=None):
        # Only a fresh, actions-off observation sample can be handed off.
        # Stop observation first. A *subsequent* live screen pulse must still
        # arrive after the child has exited before any motion worker can start.
        control = state["sample"].get("control", {})
        waiting = state["maintenance_starting"]
        if not waiting and (self.transition or self.stopping or not self.observation_host
                or control.get("actions_enabled") is not False or control.get("owner")):
            raise ValueError("Wait for observations with actions off.")
        # Accept a repeat tap while observations warm up. A live pulse must
        # still verify fresh, unowned control before stopping that process.
        if not waiting:
            self.stop()
        self.awaiting_sample = waiting
        self.pending_job = job
        self.resume_observations = True
        self.session = secrets.token_hex(16)
        self.maintenance = dict(job=job, stage="Preparing hardware", result="running", error="")
        if job == "qa":
            self.begin_sections(section)
        if waiting:
            self.maintenance["stage"] = "Waiting for sensor startup"
        now = time.monotonic()
        self.pulse_deadline = now + 1.5
        self.job_deadline = now + 20
        return {"session": self.session}

    def stop(self):
        if self.pending_job:
            self.pending_job = None
            self.session = None
            self.maintenance["result"] = "cancelled"
            self.finish_sections()
        self.auto_observe = False
        self.epoch = secrets.token_hex(16)
        if self.process and not self.stopping:
            self.session = None
            self.stopping = True
            self.message = "Stopping. Waiting for hardware release."
            interrupt = self.mode in MAINTENANCE or self.mode == "untorque"
            self.process.send_signal(signal.SIGINT if interrupt else signal.SIGTERM)

    def tick(self):
        self.refresh()
        if self.resume_observations and not self.process and not self.pending_job:
            self.resume_observations = False
            self.auto_observe = True
            self.next_observe = time.monotonic()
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
            if self.pending_job and op not in ("stop", "maintenancePulse"):
                raise ValueError("Maintenance is preparing the hardware.")
            if op == "disarm" and self.observation_host and self.process:
                self.session = None
                self.request_actions(False)
                self.mode = "disarming"
                self.epoch = secrets.token_hex(16)
                return {}
            if op == "stop":
                if "session" in request:
                    if not self.session or request["session"] != self.session:
                        raise ValueError("Maintenance session ended.")
                elif "epoch" in request and request["epoch"] != self.epoch:
                    raise ValueError("Session changed. Check the current operation.")
                self.stop()
                return {}
            if op == "maintenancePulse":
                if self.pending_job:
                    if not self.session or request.get("session") != self.session or self.expired():
                        raise ValueError("Maintenance session ended.")
                    if self.awaiting_sample:
                        control = state["sample"].get("control", {})
                        if (not self.process or self.mode != "observe" or self.transition
                                or self.stopping or control.get("owner") or control.get("actions_enabled")):
                            self.pending_job = self.session = None
                            self.resume_observations = False
                            self.maintenance.update(result="failed", error="Observation session changed.")
                            self.finish_sections()
                            raise ValueError("Observation session changed.")
                        if control.get("actions_enabled") is False:
                            self.awaiting_sample = False
                            self.stopping = True
                            self.epoch = secrets.token_hex(16)
                            self.process.send_signal(signal.SIGTERM)
                            self.maintenance["stage"] = "Preparing hardware"
                    if self.process:
                        self.pulse_deadline = time.monotonic() + 1.5
                        return {}
                    job, self.pending_job = self.pending_job, None
                    try:
                        self.start(job, self.maintenance.get("section"))
                    except (OSError, ValueError):
                        self.session = None
                        self.maintenance.update(result="failed", error="Could not acquire hardware.")
                        self.finish_sections()
                        raise
                    self.session = request["session"]
                if (self.mode not in MAINTENANCE or self.stopping or self.expired()
                        or not self.session or request.get("session") != self.session):
                    raise ValueError("Maintenance session ended.")
                if not self.armed:
                    self.channel.send(b"1")
                    self.armed = True
                self.pulse_deadline = time.monotonic() + 1.5
                return self.preview if self.mode == "qa" else {}
            section = None
            if op == "qaSection":
                section = request.get("section")
                if section not in SECTIONS:
                    raise ValueError("Unknown QA section.")
                op = "qa"
            elif "section" in request:
                raise ValueError("Use the individual QA operation.")
            if op in JOBS:
                if request.get("epoch") != self.epoch:
                    raise ValueError("Session changed. Confirm again.")
                if request.get("confirmed") is not True:
                    raise ValueError("Confirm this operation.")
                if op in MAINTENANCE:
                    if (section is None or section in MOTION) and request.get("poseReady") is not True:
                        raise ValueError("Confirm the calibration pose.")
                    if op in ("full", "qa") and (section is None or section in MOTION) and (
                        request.get("motionReady") is not True
                        or (section in (None, "calibration") and request.get("resetAcknowledged") is not True)
                    ):
                        raise ValueError("Acknowledge physical movement and range replacement.")
                    if self.mode == "observe" and self.process:
                        return self.prepare_maintenance(op, state, section)
                grants = request.get("studioParts")
                if grants is not None:
                    profile = state["sample"].get("capabilities", {}).get("connector")
                    if (op != "remote" or self.mode != "observe" or not profile
                            or profile.get("version") != 1 or profile.get("boot") != request.get("studioBoot")
                            or not isinstance(grants, list) or len(grants) > 4
                            or any(p not in profile["parts"] for p in grants)):
                        raise ValueError("Robot changed. Review Studio access again.")
                if op == "remote" and self.mode == "observe" and self.process and not self.transition:
                    self.session = secrets.token_hex(16)
                    self.sequence = -1
                    self.request_actions(True, grants)
                    self.mode = "remote"
                    self.epoch = secrets.token_hex(16)
                    return {"session": self.session}
                return {"session": self.start(op, section)}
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
                if control.get("drivers") and request.get("key"):
                    raise ValueError("Remote driver active. Wait for release.")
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


class PairPrompt:
    """One-use display requests for the selected LAN API host. Never includes a code."""
    def __init__(self):
        self.tokens = {}
        self.next_allowed = 0.0

    def offer(self, peer):
        if not pairing_peer(peer):
            return None
        now = time.monotonic()
        self.tokens = {k: v for k, v in self.tokens.items() if v > now}
        if len(self.tokens) >= 12:
            self.tokens.pop(next(iter(self.tokens)))
        token = secrets.token_hex(16)
        self.tokens[token] = now + 120
        return token

    def request(self, peer, token, supervisor):
        now = time.monotonic()
        if now < self.next_allowed or self.tokens.get(token, 0) <= now or not pairing_peer(peer):
            return
        self.tokens.clear()
        with supervisor.guard:
            state = supervisor.status()
            if supervisor.can_prompt(state["sample"]):
                supervisor.pair_prompt = secrets.token_hex(8)
                supervisor.pair_until = now + 5
                self.next_allowed = now + 15


def discovery():
    prompts = PairPrompt()
    version = None

    def refresh_version():
        # dpkg-query can take up to two seconds. Version is optional display
        # metadata. Never hold up a reply or the pairing channel to obtain it.
        nonlocal version
        version = kiosk_version()

    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.bind(("", 42111))
        identity = device_id()
        lookup = threading.Thread(target=refresh_version, daemon=True)
        lookup.start()
        next_check = time.monotonic() + 30
        while True:
            data, peer = udp.recvfrom(1024)
            if data.startswith(b"SOURCCEY_SHOW_PAIR_CODE_V1 "):
                prompts.request(peer[0], data.split(b" ", 1)[1].decode("ascii", "replace"), manager)
                continue
            if data.strip() != MAGIC.encode():
                continue
            with manager.guard:
                state = manager.status()
            sample = state["sample"]
            payload = dict(
                kiosk_version=version,
                pair_prompt_token=prompts.offer(peer[0]),
                discovery_magic=MAGIC,
                protocol="sourccey-lan/v1",
                id=identity,
                name="Sourccey",
                model="Sourccey",
                robot_type="sourccey",
                host_running=state["mode"] in ("remote", "observe") and bool(sample),
                actions_enabled=state["mode"] == "remote" and bool(sample.get("control", {}).get("actions_enabled")),
                command_port=5555,
                observation_port=5556,
                battery_data=sample.get("battery"),
                thermal_data=thermal_info(),
            )
            try:
                udp.sendto(json.dumps(payload).encode(), peer)
            except OSError:
                continue
            if time.monotonic() >= next_check and not lookup.is_alive():
                lookup = threading.Thread(target=refresh_version, daemon=True)
                lookup.start()
                next_check = time.monotonic() + 30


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
