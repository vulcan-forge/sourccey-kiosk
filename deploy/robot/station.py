"""Unprivileged settings. Device tokens stay private; network keys need explicit reveal."""

import fcntl
import ipaddress
import json
import os
import pwd
import re
import socket
import stat
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path
from urllib.parse import urlparse

CACHE = Path.home() / ".cache/huggingface/lerobot"
SETTINGS = Path.home() / ".config/sourccey-kiosk"
RUNTIME_LOG = Path("/var/log/sourccey-host/runtime.log")
DOMAINS = {
    "production": "app.vulcanrobotics.ai",
    "staging": "app.staging.vulcanrobotics.ai",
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


def private_host(host):
    if host == "localhost":
        return True
    try:
        address = ipaddress.ip_address(host)
        return (
            address.is_private
            and not address.is_unspecified
            and not address.is_multicast
        )
    except ValueError:
        return False


def origin(value):
    parsed = urlparse(value if "://" in value else "https://" + value)
    if (
        parsed.username
        or parsed.password
        or parsed.query
        or parsed.fragment
        or parsed.path not in ("", "/")
        or not parsed.hostname
        or not (
            parsed.scheme == "https"
            or parsed.scheme == "http"
            and private_host(parsed.hostname)
        )
    ):
        raise ValueError(
            "Use HTTPS, or HTTP on a private development LAN. Enter an origin without a path or credentials."
        )
    parsed.port
    return parsed.scheme + "://" + parsed.netloc


def environment_info():
    env = environment()
    custom = read(SETTINGS / "custom-environment.json", {})
    api = custom.get("api", "") if env == "local" else "https://" + DOMAINS[env]
    portal = custom.get("portal", "") if env == "local" else "https://" + DOMAINS[env]
    return {
        "environment": env,
        "api": api,
        "portal": portal,
        "customApi": custom.get("api", ""),
        "customPortal": custom.get("portal", ""),
    }


def credentials():
    return CACHE / "pairing" / environment() / "vulcan_app_credentials.json"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def request(url, data=None, token=None):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    req = urllib.request.Request(
        url, json.dumps(data).encode() if data is not None else None, headers
    )
    with urllib.request.build_opener(NoRedirect).open(req, timeout=8) as response:
        raw = response.read(65536)
        return json.loads(raw) if raw else {}


def pairing_peer(address):
    # Only the PC explicitly selected in Developer Settings can ask an unpaired
    # robot to display a code. No address or server is accepted from the packet.
    try:
        info = environment_info()
        return (
            info["environment"] == "local"
            and urlparse(origin(info["api"])).hostname == address
            and private_host(address)
            and not credentials().exists()
        )
    except (OSError, ValueError, TypeError, AttributeError):
        return False


def display_logs(text):
    # Older runtimes repeated the same session lookup error every seven seconds.
    output = []
    repeats = 0
    for line in text.splitlines():
        if re.search(r"(?i)token|password|authorization|secret|credentials|bearer ", line):
            line = "[redacted]"
        else:
            line = re.sub(r"(?:session_id|robot_id|ws_url)=\S+", "[redacted]", line)
        if "websocket_relay.config_failed" in line and "timed out" in line:
            repeats += 1
            summary = line.split("websocket_relay.", 1)[0] + f"Relay lookup timed out ({repeats} attempts)"
            if repeats > 1:
                output[-1] = summary
                continue
            line = summary
        else:
            repeats = 0
        output.append(line)
    return "\n".join(output)


def kiosk_version():
    try:
        version = subprocess.check_output(
            ["/usr/bin/dpkg-query", "--show", "--showformat=${Version}", "sourccey-kiosk"],
            text=True, timeout=2, stderr=subprocess.DEVNULL,
        ).strip().replace("~", "-")
        if re.fullmatch(r"[0-9]+[.][0-9]+[.][0-9]+(?:-[A-Za-z0-9.-]+)?", version):
            return version
    except (OSError, subprocess.SubprocessError):
        pass
    return None


def robot_name():
    version = kiosk_version()
    return "Sourccey · " + socket.gethostname()[:32] + (" · v" + version if version else "")


def device_id():
    SETTINGS.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (SETTINGS / "device-id.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        path = SETTINGS / "device-id.json"
        value = read(path, None)
        if not value:
            value = str(uuid.uuid4())
            save(path, value)
        return str(uuid.UUID(value))


def pairing(refresh, code="", registration=None):
    env = environment()
    info = environment_info()
    api = origin(info["api"]) if info["api"] else ""
    domain = info["portal"].removeprefix("https://")
    if not api:
        if refresh:
            raise ValueError(
                "Save the local API and portal URLs in Developer Settings first"
            )
        return {"environment": env, "portal": domain, "status": None}
    path = credentials()
    state = read(path, {})
    # A local Studio PC can change addresses. Never send the old token to the
    # new server or erase it just because the operator opened pairing settings.
    # Only a completed registration below can replace the saved connection.
    if state.get("relay_http_base_url") != api:
        state = {}
    if code:
        code = code.strip().lower()
        if not re.fullmatch(r"[a-f0-9]{32}", code):
            raise ValueError("Enter the one-time code from Vulcan Robot connections")
        result = request(
            api + "/api/v1/bridge/pair",
            {
                "code": code,
                "name": robot_name(),
                "kind": "robot",
                "device_id": device_id(),
            },
        )
    if code or registration is not None:
        if registration is not None:
            result = registration
        if (
            result.get("protocol") != "vulcan-robot/v1"
            or not result.get("token")
            or not result.get("robotId")
        ):
            raise ValueError("The server did not register this robot")
        state = {
            "version": 2,
            "protocol": "vulcan-robot/v1",
            "relay_http_base_url": api,
            "relay_ws_base_url": api.replace("https://", "wss://", 1).replace(
                "http://", "ws://", 1
            ),
            "device_id": device_id(),
            "owned_robot_id": result["robotId"],
            "bridge_id": result["bridgeId"],
            "device_auth_token": result["token"],
            "saved_at_ms": int(time.time() * 1000),
            "allow_insecure_local": env == "local" and api.startswith("http://"),
        }
        save(path, state)
    elif refresh and state:
        try:
            request(
                api + "/api/v1/robot/session/active", token=state["device_auth_token"]
            )
        except urllib.error.HTTPError as exc:
            if exc.code not in (401, 403):
                raise
            path.unlink(missing_ok=True)
            state = {}
    return {
        "environment": env,
        "portal": domain,
        "status": "claimed" if state else None,
        "deviceId": state.get("device_id"),
        "robotId": state.get("owned_robot_id"),
        "api": api,
    }


def robot_code(action, code, check):
    # The bearer proof never enters the webview. Serialize all attempts under
    # pair.lock and bind the proof to the exact API that issued it.
    path = SETTINGS / "pending-pair.json"
    info = environment_info()
    if not info["api"]:
        raise ValueError("Missing pairing server")
    api = origin(info["api"])
    url = api + "/api/v1/bridge/code"
    if action == "start":
        result = request(url, {
            "action": "start",
            "device_id": device_id(),
            "name": robot_name(),
        })
        if not (
            re.fullmatch(r"[A-F0-9]{12}", result["code"])
            and re.fullmatch(r"[a-f0-9]{64}", result["proof"])
            and 0 < result["expiresIn"] <= 300
        ):
            raise ValueError("Invalid server response")
        save(path, {
            "api": api, "code": result["code"], "proof": result["proof"],
            "expires": time.time() + result["expiresIn"],
        })
        return {"code": result["code"], "expiresIn": result["expiresIn"]}

    pending = read(path, {})
    if pending.get("api") != api or pending.get("code") != code:
        raise ValueError("Pairing attempt changed")
    if time.time() >= pending["expires"]:
        path.unlink(missing_ok=True)
        return {"expired": True}
    if action == "cancel":
        path.unlink(missing_ok=True)
    result = request(url, {"action": action, "code": code, "check": check}, pending["proof"])
    if action == "confirm":
        if result["robotId"] != result["bridgeId"] + ":" + device_id():
            raise ValueError("Unexpected robot")
        status = pairing(False, registration=result)
        path.unlink(missing_ok=True)
        return status
    return {"check": result.get("check")}


def number(path):
    try:
        return int(Path(path).read_text())
    except (OSError, ValueError):
        return None


def thermal_info():
    temp = number("/sys/class/thermal/thermal_zone0/temp")
    fan = next((number(p) for p in Path("/sys/class/hwmon").glob("*/fan1_input")), None)
    return dict(
        temperature_celsius=temp / 1000 if temp is not None else None,
        status="unknown",
        fan_speed_rpm=fan,
        fan_running=fan > 0 if fan is not None else None,
    )


def system_info():
    thermal = thermal_info()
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
    try:
        pcm = Path("/proc/asound/pcm").read_text()
        devices["audio"] = bool(re.search(r"playback\s+[1-9]", pcm))
        devices["microphone"] = bool(re.search(r"capture\s+[1-9]", pcm))
    except OSError:
        devices["audio"] = False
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


def interface_addresses(devices):
    names = {name for name, kind, *_ in devices if kind in ("wifi", "ethernet")}
    try:
        links = json.loads(subprocess.check_output(
            ["/usr/sbin/ip", "-j", "address", "show"], timeout=2
        ))
    except (OSError, subprocess.SubprocessError, ValueError):
        # Address details are optional. Keep network controls available.
        return {}
    return {
        link["ifname"]: {
            "mac": link.get("address"),
            "ips": [
                addr["local"] for addr in link.get("addr_info", [])
                if addr.get("scope") == "global" and "local" in addr
            ],
        }
        for link in links if link.get("ifname") in names
    }


def network():
    devices = rows(nm("-f", "DEVICE,TYPE,STATE,CONNECTION", "device"))
    saved = rows(nm("-f", "UUID,NAME,TYPE", "connection", "show"))
    hotspot = {"active": False, "uuid": None, "ssid": None}
    for device, kind, state, connection in devices:
        if kind != "wifi" or state != "connected":
            continue
        profile = next((p for p in saved if p[1] == connection), None)
        if (
            profile
            and nm(
                "-g", "802-11-wireless.mode", "connection", "show", "uuid", profile[0]
            ).strip()
            == "ap"
        ):
            hotspot = {
                "active": True,
                "uuid": profile[0],
                "ssid": nm(
                    "-g",
                    "802-11-wireless.ssid",
                    "connection",
                    "show",
                    "uuid",
                    profile[0],
                ).strip(),
            }
    stored = read(SETTINGS / "hotspot.json", {})
    hotspot.update(
        configured=bool(stored.get("password")),
        savedSSID=stored.get("ssid", "Sourccey"),
    )
    wifi = (
        rows(nm("-f", "SSID,SIGNAL,SECURITY,IN-USE", "device", "wifi", "list"))
        if not hotspot["active"] and any(d[1] == "wifi" for d in devices)
        else []
    )
    return dict(
        devices=devices,
        addresses=interface_addresses(devices),
        saved=[
            p
            for p in saved
            if p[2] in ("802-11-wireless", "802-3-ethernet", "wifi", "ethernet")
            and p[0] != stored.get("uuid")
            and p[0] != hotspot["uuid"]
        ],
        wifi=wifi,
        hotspot=hotspot,
        wifiEnabled=nm("radio", "wifi").strip() == "enabled",
        ip=subprocess.check_output(["hostname", "-I"], text=True, timeout=2).strip(),
    )


def hotspot_values(name, password):
    stored = read(SETTINGS / "hotspot.json", {})
    name, password = (
        name or stored.get("ssid", ""),
        password or stored.get("password", ""),
    )
    if not 8 <= len(password) <= 63 or not 1 <= len(name.encode()) <= 32:
        raise ValueError("Choose a network name and an 8–63 character password.")
    return name, password, stored


def start_hotspot(name, password):
    name, password, stored = hotspot_values(name, password)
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
    save(
        SETTINGS / "hotspot.json", {"ssid": name, "password": password, "uuid": profile}
    )
    if stored.get("uuid"):
        try:
            nm("connection", "delete", "uuid", str(uuid.UUID(stored["uuid"])))
        except ValueError:
            pass


class WifiJoinError(Exception):
    """Only fixed, user-facing messages may cross the kiosk boundary."""


JOIN_WAIT = 60


def join_wifi(name, password):
    if not name or len(name.encode()) > 32:
        raise WifiJoinError("Enter a Wi-Fi name between 1 and 32 bytes.")
    # Supply one answer on a private pipe. Never put the key in argv or
    # wait for a particular terminal prompt before delivering it.
    timeout = f"Wi-Fi did not connect within {JOIN_WAIT} seconds. Refresh and try again."
    try:
        result = subprocess.run(
            [
                "/usr/bin/nmcli", "--wait", str(JOIN_WAIT), "--ask",
                "device", "wifi", "connect", name,
            ],
            input=(password + "\n").encode() if password else b"",
            capture_output=True,
            timeout=JOIN_WAIT + 5,
            env=dict(os.environ, LC_ALL="C.UTF-8"),
        )
    except subprocess.TimeoutExpired:
        raise WifiJoinError(timeout) from None
    except OSError:
        raise WifiJoinError("Could not start the NetworkManager Wi-Fi tool.") from None
    if result.returncode == 0:
        return

    # nmcli output may include identifiers or echoed input. Never return it.
    error = result.stderr.lower()
    if result.returncode == 3:
        raise WifiJoinError(timeout)
    if result.returncode == 8:
        raise WifiJoinError("NetworkManager is not running.")
    if b"not authorized" in error or b"permission denied" in error:
        raise WifiJoinError("NetworkManager denied permission to join Wi-Fi.")
    if b"ip configuration" in error or b"dhcp" in error:
        raise WifiJoinError("Wi-Fi could not obtain an IP address. Check the router's DHCP settings.")
    if result.returncode == 10 or b"no network with ssid" in error:
        raise WifiJoinError("Wi-Fi network or adapter not found. Refresh the network list.")
    if b"secrets" in error or b"password" in error or b"authentication failed" in error:
        raise WifiJoinError("Wi-Fi authentication failed. Check the password and saved connection.")
    raise WifiJoinError(
        f"Wi-Fi activation failed (nmcli exit {result.returncode}). Check the NetworkManager log."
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


ARM_JOINTS = ("shoulder_pan", "shoulder_lift", "elbow_flex", "wrist_flex", "wrist_roll", "gripper")


def complete_calibration(value):
    if not isinstance(value, dict):
        return False
    for joint in ARM_JOINTS:
        motor = value.get(joint)
        if not isinstance(motor, dict) or not all(
            type(motor.get(field)) is int
            for field in ("id", "drive_mode", "homing_offset", "range_min", "range_max")
        ):
            return False
        if motor["range_min"] >= motor["range_max"]:
            return False
    return True


def _handle(data):
    op = data["op"]
    name = field(data, "name")
    password = field(data, "password")
    if op == "calibration":
        root = (
            Path(os.environ.get("HF_LEROBOT_CALIBRATION", str(CACHE / "calibration")))
            / "robots/sourccey_follower"
        )
        result = {}
        for side in ("left", "right"):
            path = root / ("sourccey_" + side + ".json")
            try:
                value = (
                    json.loads(path.read_text())
                    if path.stat().st_size <= 65536
                    else None
                )
                result[side] = {"saved": complete_calibration(value)}
                if result[side]["saved"] and data.get("include_values") is True:
                    result[side]["joints"] = {
                        name: {field: value[name][field] for field in ("id", "drive_mode", "homing_offset", "range_min", "range_max")}
                        for name in ARM_JOINTS
                    }
            except (OSError, ValueError):
                result[side] = {"saved": False}
        return result
    if op == "system":
        return dict(
            **system_info(),
            ip=subprocess.check_output(
                ["hostname", "-I"], text=True, timeout=2
            ).strip(),
            passwordChanged=(SETTINGS / "password-set").exists(),
            runtime=read(Path("/etc/sourccey-kiosk/runtime.json"), None),
            username=pwd.getpwuid(os.getuid()).pw_name,
        )
    if op == "logs":
        lines = subprocess.check_output(
            [
                "journalctl",
                "--user-unit=sourccey-kiosk.service",
                "-n",
                "50",
                "--no-pager",
                "--since=@" + str(int(read(SETTINGS / "logs-since.json", 0))),
            ],
            text=True,
            timeout=4,
        )
        log = RUNTIME_LOG
        if log.exists():
            with log.open("rb") as stream:
                stream.seek(max(0, log.stat().st_size - 24000))
                lines += "\n" + stream.read(24000).decode(errors="replace")
        return display_logs(lines[-32000:])
    if op == "clearLogs":
        path = RUNTIME_LOG
        if path.exists():
            fd = os.open(path, os.O_WRONLY | os.O_NOFOLLOW)
            try:
                if not stat.S_ISREG(os.fstat(fd).st_mode):
                    raise ValueError("Unexpected log file")
                os.ftruncate(fd, 0)
            finally:
                os.close(fd)
        save(SETTINGS / "logs-since.json", time.time())
        return {}
    if op == "robotDisplay":
        if name not in ("poll", "ask", "cancel"):
            raise ValueError("Unknown workspace action")
        info = environment_info()
        state = read(credentials(), {})
        api = origin(info["api"])
        if api != state.get("relay_http_base_url"):
            raise ValueError("Pair this environment first")
        payload = {"action": name, "id": field(data, "id")}
        if name == "ask":
            text = data.get("text")
            if not isinstance(text, str) or not 0 < len(text.strip()) <= 500:
                raise ValueError("Invalid chat message")
            payload["text"] = text
        reply = request(api + "/api/v1/bridge/display", payload, state["device_auth_token"])
        return {key: reply.get(key) for key in ("id", "panel", "agent", "answer")}
    if op == "environmentStatus":
        return environment_info()
    if op in ("pair", "pairStatus", "environment", "robotCode"):
        SETTINGS.mkdir(parents=True, exist_ok=True, mode=0o700)
        with (SETTINGS / "pair.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            if op == "robotCode":
                if name not in ("start", "poll", "confirm", "cancel"):
                    raise ValueError("Unknown pairing operation")
                return robot_code(name, field(data, "code"), field(data, "check"))
            if op == "environment" or (op == "pair" and name):
                (SETTINGS / "pending-pair.json").unlink(missing_ok=True)
            if op == "environment":
                if name not in (*DOMAINS, "local"):
                    raise ValueError("Unknown environment")
                if name == "local":
                    api, portal = field(data, "api"), field(data, "portal")
                    if api or portal:
                        save(
                            SETTINGS / "custom-environment.json",
                            {"api": origin(api), "portal": origin(portal)},
                        )
                save(SETTINGS / "environment.json", name)
                return environment_info()
            return pairing(op == "pair", name if op == "pair" else "")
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
        join_wifi(name, password)
        try:
            return network()
        except Exception:
            raise WifiJoinError("Wi-Fi connected, but status could not refresh. Reopen Wi-Fi.") from None
    elif op == "hotspot":
        start_hotspot(name, password)
    elif op == "saveHotspot":
        name, password, stored = hotspot_values(name, password)
        if network()["hotspot"]["active"]:
            start_hotspot(name, password)
        else:
            save(
                SETTINGS / "hotspot.json",
                {**stored, "ssid": name, "password": password},
            )
    elif op == "hotspotSecret":
        return {"password": read(SETTINGS / "hotspot.json", {}).get("password", "")}
    elif op == "wifiMode":
        current = network()["hotspot"]
        if current["active"]:
            nm("connection", "down", "uuid", str(uuid.UUID(current["uuid"])))
        choices = rows(nm("-f", "UUID,TYPE,TIMESTAMP", "connection", "show"))
        for profile, kind, _ in sorted(
            choices, key=lambda p: int(p[2]) if p[2].isdigit() else 0, reverse=True
        ):
            if (
                kind in ("802-11-wireless", "wifi")
                and nm(
                    "-g", "802-11-wireless.mode", "connection", "show", "uuid", profile
                ).strip()
                != "ap"
            ):
                try:
                    nm("connection", "up", "uuid", str(uuid.UUID(profile)))
                    break
                except ValueError:
                    continue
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
        nm("radio", "wifi", "off" if name == "off" else "on")
    elif op != "network":
        raise ValueError("Unknown operation")
    return network()


def handle(data):
    if data.get("op") not in (
        "join",
        "hotspot",
        "saveHotspot",
        "wifiMode",
        "activate",
        "forget",
        "disconnect",
        "ethernet",
        "radio",
    ):
        return _handle(data)
    SETTINGS.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (SETTINGS / "network.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as exc:
            if data["op"] == "join":
                raise WifiJoinError("Another network change is in progress. Try again shortly.") from exc
            raise ValueError(
                "Another network setting is being changed. Try again shortly."
            ) from exc
        return _handle(data)


if __name__ == "__main__":
    try:
        print(json.dumps({"data": handle(json.loads(sys.stdin.buffer.read(4096)))}))
    except WifiJoinError as exc:
        print(json.dumps({"error": str(exc)}))
    except Exception:
        print(
            json.dumps(
                {
                    "error": "Request failed. Check the connection, credentials and device setup."
                }
            )
        )
