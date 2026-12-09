#!/usr/bin/python3
"""Control action acceptance through the existing host. Never open hardware."""

import argparse
import json
import socket
import sys
import time
from pathlib import Path

CONTROL = Path("/run/sourccey-host/control")


class ControlError(Exception):
    pass


def request(op, **values):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(2)
        client.connect(str(CONTROL))
        client.sendall(json.dumps(dict(op=op, **values)).encode() + b"\n")
        with client.makefile("rb") as stream:
            raw = stream.readline(65537)
    if not raw.endswith(b"\n") or len(raw) > 65536:
        raise ControlError("Invalid host response.")
    reply = json.loads(raw)
    if "error" in reply:
        raise ControlError(reply["error"])
    return reply["data"]


def summary(state):
    sample = state.get("sample", {})
    control = sample.get("control", {})
    return {
        "mode": state["mode"],
        "actions_enabled": control.get("actions_enabled"),
        "owner": control.get("owner"),
        "observations_running": bool(sample.get("pid"))
        and state["mode"] in ("observe", "remote", "disarming"),
        "capabilities": sample.get("capabilities", {}),
        "runtime": state.get("runtime", {}),
        "message": control.get("error") or state.get("message", ""),
    }


def change(command, timeout):
    state = request("status")
    if state.get("protocol") != 1:
        raise ControlError("Unsupported host protocol.")
    enabled = state.get("sample", {}).get("control", {}).get("actions_enabled")
    if command == "status":
        return summary(state)
    if command == "start":
        if state["mode"] == "remote":
            # Do not reset an existing session or take over workstation control.
            if enabled is True:
                return summary(state)
            raise ControlError(
                "Actions are still enabling or telemetry is stale. Check status."
            )
        if state["mode"] not in ("idle", "observe") or state.get("stopping"):
            raise ControlError("Another operation is active. Stop it in the kiosk first.")
        request("remote", confirmed=True, epoch=state["epoch"])
    else:
        if state["mode"] == "idle":
            return summary(state)
        if state["mode"] not in ("observe", "remote", "disarming"):
            raise ControlError("Another operation is active. Stop it in the kiosk first.")
        if state["mode"] != "disarming":
            # Disarm even with stale telemetry. The supervisor retains observations.
            request("disarm")
    deadline = time.monotonic() + timeout
    while True:
        state = request("status")
        result = summary(state)
        if (
            command == "start"
            and state["mode"] == "remote"
            and result["actions_enabled"] is True
        ):
            return result
        if (
            command == "stop"
            and state["mode"] == "observe"
            and result["actions_enabled"] is False
        ):
            return result
        if result["message"] and state["mode"] in ("idle", "observe"):
            raise ControlError(result["message"])
        if time.monotonic() >= deadline:
            raise ControlError(
                "Host has not confirmed the change. Check robot-control status and service logs."
            )
        time.sleep(0.1)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("start", "stop", "status"))
    parser.add_argument("--json", action="store_true", help="Print status as JSON")
    parser.add_argument(
        "--timeout", type=float, default=20,
        help="Confirmation timeout in seconds (default: 20)",
    )
    args = parser.parse_args(argv)
    if not 0 < args.timeout <= 120:
        parser.error("--timeout must be greater than zero and at most 120 seconds")
    try:
        result = change(args.command, args.timeout)
    except (OSError, ValueError, KeyError, TypeError, ControlError) as exc:
        if isinstance(exc, FileNotFoundError):
            message = "Host is not running. Check systemctl status sourccey-host.service."
        elif isinstance(exc, PermissionError):
            message = "Run as the kiosk login account, or use sudo."
        else:
            message = str(exc)
        print("robot-control: " + message, file=sys.stderr)
        return 1
    if args.json:
        print(json.dumps(result, indent=2))
    else:
        if result["actions_enabled"] is True:
            owner = result["owner"]
            print(
                "Waiting for commands." if not owner
                else f"Accepting actions; control owner: {owner}."
            )
        elif result["actions_enabled"] is False:
            print("Actions disabled.")
        else:
            print("Actions unconfirmed; mode: " + result["mode"] + ".")
        print("Observations: " + ("running." if result["observations_running"] else "not confirmed."))
        if result["message"]:
            print(result["message"])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
