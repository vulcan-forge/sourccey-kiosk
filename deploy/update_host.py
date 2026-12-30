"""Coordinate a kiosk update through the existing supervisor. Never open devices."""

import time

from robot.control import ControlError, request

JOINTS = (
    "shoulder_pan",
    "shoulder_lift",
    "elbow_flex",
    "wrist_flex",
    "wrist_roll",
    "gripper",
)
CAMERAS = {
    "front_left": "front left",
    "front_right": "front right",
    "front_bottom": "front bottom",
    "wrist_left": "left wrist",
    "wrist_right": "right wrist",
}


def observing(state):
    sample = state.get("sample") or {}
    control = sample.get("control") or {}
    return (
        state.get("mode") == "observe"
        and not state.get("stopping")
        and sample.get("pid")
        and control.get("actions_enabled") is False
        and control.get("owner") is None
        and not control.get("drivers")
    )


def missing_hardware(sample):
    missing = [] if sample.get("imu") is True else ["IMU"]
    motors = sample.get("motors") or {}
    for side in ("left", "right"):
        for joint in JOINTS:
            key = f"{side}_{joint}"
            motor = motors.get(key) or {}
            age = motor.get("age_s")
            if not (
                motor.get("connected") is True
                and type(age) in (int, float)
                and 0 <= age < 10
            ):
                missing.append(key.replace("_", " "))
    cameras = sample.get("cameras") or {}
    for name, label in CAMERAS.items():
        if cameras.get(name) is not True:
            missing.append(label + " camera")
    return missing


class HostBusy(Exception):
    """The update may be retried when the current session is finished."""


def status():
    state = request("status")
    if state.get("protocol") != 1 or not state.get("epoch"):
        raise ControlError("Unsupported supervisor protocol.")
    return state


class UpdateHost:
    def __init__(self, runner):
        self.runner = runner
        self.native = False
        self.paused = False
        self.epoch = None

    def pause(self, controllers):
        try:
            state = status()
            if (
                state.get("stopping")
                or (state.get("maintenance") or {}).get("result") == "running"
            ):
                raise HostBusy(
                    "Wait for robot maintenance or shutdown to finish, then retry."
                )
            if state["mode"] == "idle":
                return  # Respect an intentionally stopped observation host.
            if not observing(state):
                raise HostBusy(
                    "Finish robot control or maintenance and wait for actions to turn off, then retry."
                )
            # Legacy controllers do not take the motion lock. Leave the
            # current observation session alone if any other owner is present.
            if any(pid != str(state["sample"]["pid"]) for pid, _ in controllers):
                raise HostBusy("Stop the separate robot controller before updating.")
            if (state.get("runtime") or {}).get("implementation") == "native":
                # Unlike the old child process, the Rust supervisor owns the
                # hardware lock for its entire lifetime. Fence control first.
                pid = str(state["sample"]["pid"])
                if (
                    controllers != [(pid, "sourccey-host")]
                    or self.runner(
                        [
                            "systemctl",
                            "show",
                            "--property=MainPID",
                            "--value",
                            "sourccey-host.service",
                        ]
                    ).stdout.strip()
                    != pid
                ):
                    raise HostBusy(
                        "The native service identity changed. Retry when idle."
                    )
                ack = request("pause_update", epoch=state["epoch"])
                if ack.get("paused") is not True:
                    raise HostBusy("The robot did not confirm its update pause.")
                self.native = self.paused = True
                self.runner(["systemctl", "stop", "sourccey-host.service"])
                return
            # The supervisor rejects this stop if ownership changed since status.
            request("stop", epoch=state["epoch"])
            self.paused = True
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                state = status()
                if not state.get("stopping"):
                    if state["mode"] != "idle":
                        raise HostBusy("The robot session changed. Retry when idle.")
                    self.epoch = state["epoch"]
                    return
                time.sleep(0.2)
            raise HostBusy(
                "The observation host did not stop in time. Check robot status."
            )
        except (
            OSError,
            ControlError,
            KeyError,
            TypeError,
            ValueError,
            AttributeError,
        ) as exc:
            raise HostBusy(
                "Cannot confirm the robot is idle. Check robot status and retry."
            ) from exc

    def restore(self):
        if self.native:
            # Start only the fixed unit after the caller releases the lock.
            # No action enable, leases or input are restored across restart.
            self.runner(["systemctl", "start", "sourccey-host.service"])
            deadline = time.monotonic() + 45
            warning = "Could not verify the restarted native host. Check service logs."
            while time.monotonic() < deadline:
                try:
                    state = status()
                    if observing(state):
                        missing = missing_hardware(state["sample"])
                        if not missing:
                            return ""
                        warning = "No fresh reading from " + ", ".join(missing) + "."
                    elif state["mode"] != "observe" or state.get("stopping"):
                        return "Robot state changed. Check the new session."
                except (
                    OSError,
                    ControlError,
                    KeyError,
                    TypeError,
                    ValueError,
                    AttributeError,
                ):
                    pass  # systemd start may return before the socket exists.
                time.sleep(1)
            return warning
        return self.restore_legacy()

    def restore_legacy(self):
        """Return a warning on failure. A hardware fault must not roll back the UI."""
        try:
            state = status()
            if (
                not self.epoch
                or state["epoch"] != self.epoch
                or state["mode"] != "idle"
                or state.get("stopping")
            ):
                return "Robot state changed. Check observations in Robot maintenance."
            request("observe", epoch=self.epoch, confirmed=True)
            deadline = time.monotonic() + 45
            warning = "Could not confirm observations. Check Robot maintenance."
            while time.monotonic() < deadline:
                state = status()
                if state["mode"] != "observe" or state.get("stopping"):
                    return "Observations changed or stopped. Check robot status."
                if observing(state):
                    missing = missing_hardware(state["sample"])
                    if not missing:
                        return ""
                    warning = "No fresh reading from " + ", ".join(missing) + "."
                else:
                    warning = "Could not confirm observations with actions off. Check robot status."
                time.sleep(1)
            return warning
        except (OSError, ControlError, KeyError, TypeError, ValueError, AttributeError):
            return "Could not restore or verify observations. Check Robot maintenance."
