"""Unprivileged Pi settings and pairing. Never return credentials to the webview."""

import datetime
import fcntl
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

CACHE = Path.home() / ".cache/huggingface/lerobot"
SETTINGS = Path.home() / ".config/sourccey-kiosk"
DOMAINS = {
    "production": "studio.vulcanrobotics.ai",
    "staging": "staging.factory.studio.vulcanrobotics.ai",
}


def save(path, value):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with tempfile.NamedTemporaryFile(dir=path.parent, mode="w", delete=False) as f:
        json.dump(value, f)
    os.replace(f.name, path)


def read(path, default):
    return json.loads(path.read_text()) if path.exists() else default


def environment():
    return read(SETTINGS / "environment.json", "production")


def credentials():
    return CACHE / "pairing" / environment() / "cloud_device_credentials.json"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def request(url, data=None, token=None):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    req = urllib.request.Request(
        url, json.dumps(data).encode() if data else None, headers
    )
    with urllib.request.build_opener(NoRedirect).open(req, timeout=8) as response:
        return {} if token else json.loads(response.read(65536))


def millis(value):
    return (
        int(datetime.datetime.fromisoformat(value).timestamp() * 1000)
        if value
        else None
    )


def pairing(refresh):
    env = environment()
    domain = DOMAINS[env]
    api = "https://api." + domain
    cred = credentials()
    path = cred.with_name("cloud_pairing_state.json")
    state = read(path, {})
    if state.get("api_base_url") not in (None, api):
        raise ValueError("Pairing environment mismatch")
    now = int(time.time() * 1000)
    if refresh and state.get("status") == "claimed":
        try:
            request(
                api + "/api/v1/robot/session/active", token=state["device_auth_token"]
            )
        except urllib.error.HTTPError as exc:
            if exc.code not in (401, 403):
                raise
            cred.unlink(missing_ok=True)
            state = {"device_id": state["device_id"]}
            save(path, state)
    if refresh and state.get("status") != "claimed":
        device = state.get("device_id") or str(uuid.uuid4())
        state.update(
            device_id=device,
            robot_model_name="sourccey",
            api_base_url=api,
            portal_base_url="https://" + domain,
        )
        save(path, state)
        session = state.get("active_session_id")
        base = api + "/api/v1/robot/bootstrap/"
        if session:
            try:
                result = request(
                    base
                    + urllib.parse.quote(session, safe="")
                    + "?"
                    + urllib.parse.urlencode({"device_id": device})
                )
            except urllib.error.HTTPError as exc:
                if exc.code not in (404, 410):
                    raise
                result = {"status": "expired"}
            if result.get("status") not in ("pending", "claimed"):
                session = None
        if not session:
            result = request(
                base + "start",
                dict(
                    device_id=device,
                    robot_model_name="sourccey",
                    default_nickname="sourccey",
                ),
            )
            session = result["session_id"]
            state["pairing_code"] = result.get("pairing_code")
        state.update(
            active_session_id=session,
            status=result["status"],
            expires_at_ms=millis(result.get("expires_at_utc")),
            claimed_at_ms=millis(result.get("claimed_at_utc")),
            owned_robot_id=result.get("owned_robot_id"),
            device_auth_token=result.get("device_auth_token"),
        )
        if state["status"] == "claimed":
            if not state["device_auth_token"] or not state["owned_robot_id"]:
                raise ValueError("Incomplete registration")
            state["pairing_code"] = None
            save(
                cred,
                dict(
                    version=1,
                    relay_http_base_url=api,
                    relay_ws_base_url="wss://api." + domain,
                    saved_at_ms=now,
                    **{
                        k: state[k]
                        for k in (
                            "device_id",
                            "owned_robot_id",
                            "robot_model_name",
                            "active_session_id",
                            "device_auth_token",
                            "claimed_at_ms",
                        )
                    },
                ),
            )
        save(path, state)
    return dict(
        environment=env,
        portal=domain,
        status=state.get("status"),
        code=state.get("pairing_code"),
        expires=state.get("expires_at_ms"),
    )


def number(path):
    try:
        return int(Path(path).read_text())
    except (OSError, ValueError):
        return None


def system_info():
    temp = number("/sys/class/thermal/thermal_zone0/temp")
    fan = next((number(p) for p in Path("/sys/class/hwmon").glob("*/fan1_input")), None)
    thermal = dict(
        temperature_celsius=temp / 1000 if temp is not None else None,
        status="unknown",
        fan_speed_rpm=fan,
        fan_running=fan > 0 if fan is not None else None,
    )
    devices = {
        name: Path("/dev", name).exists()
        for name in (
            "robotLeftArm",
            "robotRightArm",
            "cameraFrontLeft",
            "cameraFrontRight",
            "cameraWristLeft",
            "cameraWristRight",
            "cameraFrontBottom",
            "lidarFront",
        )
    }
    devices["audio"] = any(Path("/proc/asound").glob("card[0-9]*"))
    try:
        pcm = Path("/proc/asound/pcm").read_text()
        devices["microphone"] = bool(re.search(r"capture\s+[1-9]", pcm))
    except OSError:
        devices["microphone"] = False
    return dict(thermal=thermal, devices=devices)


def nm(*args):
    result = subprocess.run(
        ["/usr/bin/nmcli", "-w", "18", "-t", *args],
        stdin=subprocess.DEVNULL,
        text=True,
        capture_output=True,
        timeout=23,
        env=dict(os.environ, LC_ALL="C"),
    )
    if result.returncode:
        raise ValueError(
            "NetworkManager could not complete this request. Check the connection and password."
        )
    return result.stdout


def rows(output):
    return [
        [re.sub(r"\\(.)", r"\1", part) for part in re.split(r"(?<!\\):", line)]
        for line in output.splitlines()
    ]


def network():
    devices = rows(nm("-f", "DEVICE,TYPE,STATE,CONNECTION", "device"))
    saved = rows(nm("-f", "UUID,NAME,TYPE", "connection", "show"))
    wifi = (
        rows(nm("-f", "SSID,SIGNAL,SECURITY", "device", "wifi", "list"))
        if any(d[1] == "wifi" for d in devices)
        else []
    )
    return dict(
        devices=devices,
        saved=[
            s
            for s in saved
            if s[2] in ("802-11-wireless", "802-3-ethernet", "wifi", "ethernet")
        ],
        wifi=wifi,
        ip=subprocess.check_output(["hostname", "-I"], text=True, timeout=2).strip(),
    )


def field(data, key):
    value = data.get(key, "")
    if (
        not isinstance(value, str)
        or len(value) > 128
        or any(ord(c) < 32 for c in value)
    ):
        raise ValueError("Invalid input")
    return value


def handle(data):
    op = data["op"]
    name = field(data, "name")
    password = field(data, "password")
    if op == "system":
        return dict(
            **system_info(),
            ip=subprocess.check_output(
                ["hostname", "-I"], text=True, timeout=2
            ).strip(),
            passwordChanged=(SETTINGS / "password-set").exists(),
            runtime=read(Path("/etc/sourccey-kiosk/runtime.json"), None),
        )
    if op == "logs":
        lines = subprocess.check_output(
            [
                "journalctl",
                "--user-unit=sourccey-kiosk.service",
                "-n",
                "50",
                "--no-pager",
            ],
            text=True,
            timeout=4,
        )
        log = Path("/var/log/sourccey-host/runtime.log")
        if log.exists():
            with log.open("rb") as stream:
                stream.seek(max(0, log.stat().st_size - 24000))
                lines += "\n" + stream.read(24000).decode(errors="replace")
        return re.sub(
            r"(?i)^.*(?:token|password|authorization|secret).*$",
            "[redacted]",
            lines[-32000:],
            flags=re.M,
        )
    if op in ("pair", "pairStatus", "environment"):
        SETTINGS.mkdir(parents=True, exist_ok=True, mode=0o700)
        with (SETTINGS / "pair.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            if op == "environment":
                if name not in DOMAINS:
                    raise ValueError("Unknown environment")
                save(SETTINGS / "environment.json", name)
            return pairing(op == "pair")
    if op == "password":
        import pexpect

        current = field(data, "current")
        if len(password) < 12 or not current:
            raise ValueError("Check password")
        with pexpect.spawn(
            "/usr/bin/passwd",
            env=dict(os.environ, LC_ALL="C"),
            encoding="utf-8",
            timeout=8,
            echo=False,
        ) as child:
            for prompt, value in [
                ("Current password:", current),
                ("New password:", password),
                ("Retype new password:", password),
            ]:
                child.expect_exact(prompt)
                child.sendline(value)
            child.expect(pexpect.EOF)
            child.close()
            if child.exitstatus != 0:
                raise ValueError("Password unchanged")
        save(SETTINGS / "password-set", True)
        return {}
    if op == "join":
        import pexpect

        with pexpect.spawn(
            "/usr/bin/nmcli",
            ["-w", "20", "--ask", "device", "wifi", "connect", name],
            env=dict(os.environ, LC_ALL="C"),
            encoding="utf-8",
            timeout=24,
            echo=False,
        ) as child:
            if child.expect([r"(?i)(password|psk)[^\r\n]*:", pexpect.EOF]) == 0:
                child.sendline(password)
                child.expect(pexpect.EOF)
            child.close()
            if child.exitstatus != 0:
                raise ValueError("Could not join Wi-Fi")
    elif op == "hotspot":
        if not 8 <= len(password) <= 63 or not 1 <= len(name.encode()) <= 32:
            raise ValueError("Choose a network name and an 8–63 character password.")
        # Supply secrets through stdin, never command arguments or browser storage.
        profile = str(uuid.uuid4())
        nm(
            "connection",
            "add",
            "type",
            "wifi",
            "ifname",
            "*",
            "con-name",
            "Sourccey hotspot",
            "connection.uuid",
            profile,
            "autoconnect",
            "no",
            "ssid",
            name,
            "wifi.mode",
            "ap",
            "ipv4.method",
            "shared",
            "ipv6.method",
            "disabled",
            "wifi-sec.key-mgmt",
            "wpa-psk",
            "wifi-sec.psk-flags",
            "2",
        )
        try:
            with tempfile.NamedTemporaryFile(
                mode="w", dir=os.environ.get("XDG_RUNTIME_DIR")
            ) as secrets:
                secrets.write("802-11-wireless-security.psk:" + password + "\n")
                secrets.flush()
                nm("connection", "up", "uuid", profile, "passwd-file", secrets.name)
        except Exception:
            nm("connection", "delete", "uuid", profile)
            raise
    elif op in ("activate", "forget"):
        nm(
            "connection",
            "up" if op == "activate" else "delete",
            "uuid",
            str(uuid.UUID(name)),
        )
    elif op in ("disconnect", "ethernet"):
        nm("device", "disconnect" if op == "disconnect" else "connect", name)
    elif op == "radio":
        nm("radio", "wifi", "on")
    elif op != "network":
        raise ValueError("Unknown operation")
    return network()


if __name__ == "__main__":
    try:
        print(json.dumps({"data": handle(json.loads(sys.stdin.buffer.read(4096)))}))
    except Exception:
        print(
            json.dumps(
                {
                    "error": "Request failed. Check the connection, credentials and device setup."
                }
            )
        )
