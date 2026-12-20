"""Exclusive maintenance worker. Only the supervisor selects and starts a job."""

import json
import signal
import socket
import sys
import time
from contextlib import ExitStack

JOINTS = (
    "shoulder_pan",
    "shoulder_lift",
    "elbow_flex",
    "wrist_flex",
    "wrist_roll",
    "gripper",
)
DIRECTIONS = ("w", "s", "a", "d", "wa", "sd", "wd", "sa", "z", "x")


def calibrate(robot, full, report):
    # Run one side at a time so cancellation cannot leave background limit
    # searches running after the supervisor has released the hardware lock.
    if not robot.control_capabilities()["lift_ready"]:
        raise RuntimeError("Lift unavailable. Check the actuator and position sensor.")
    report("Finding lift limits" if full else "Checking lift calibration")
    if robot.z_actuator.calibrator.auto_calibrate(full_reset=full) is None:
        raise RuntimeError("Lift calibration failed")
    for side in ("left", "right"):
        report(("Full reset" if full else "Standard calibration") + f" · {side} arm")
        arm = getattr(robot, side + "_arm")
        arm.auto_calibrate(reverse=side == "right", full_reset=full)
        if not arm.is_calibrated:
            raise RuntimeError(
                f"{side.capitalize()} arm calibration did not match the motors"
            )


def read_joint(arm, joint):
    value = float(arm.get_observation()[joint + ".pos"])
    if not (0 if joint == "gripper" else -100) <= value <= 100:
        raise RuntimeError(f"Invalid {joint} position")
    return value


def check_arm(robot, side, report):
    arm = getattr(robot, side + "_arm")
    if not arm.is_calibrated:
        raise RuntimeError(f"{side.capitalize()} arm needs calibration")
    if not robot.send_action(
        {
            "untorque_" + side: False,
            side + "_wrist_roll.pos": read_joint(arm, "wrist_roll"),
        }
    ):
        raise RuntimeError(f"Could not engage {side} arm")
    for joint in JOINTS:
        report(f"{side.capitalize()} arm · {joint.replace('_', ' ')}")
        origin = read_joint(arm, joint)
        # Small relative moves toward the middle of the normalised range.
        delta = -4 if origin > (50 if joint == "gripper" else 0) else 4
        for target in (origin + delta, origin):
            deadline = time.monotonic() + 1.2
            while True:
                if time.monotonic() >= deadline:
                    raise RuntimeError(f"No verified {side} {joint} movement")
                if not robot.send_action({f"{side}_{joint}.pos": target}):
                    raise RuntimeError(f"{side} arm command failed")
                time.sleep(0.05)
                position = read_joint(arm, joint)
                if abs(position - origin) > 8:
                    raise RuntimeError(f"Unexpected {side} {joint} travel")
                if abs(position - target) <= 1.5:
                    break


def pulse(robot, drive_factory, key, seconds):
    # A new mapping for every key prevents slew carrying into the next direction.
    drive = drive_factory(robot)
    start = time.monotonic()
    until = start + seconds
    drive.hold.accept([key, until, 1, 0, True], start)
    try:
        if drive.hold.current(time.monotonic()) != key:
            raise RuntimeError("Drive test expired")
        while time.monotonic() < until:
            drive.tick()
            time.sleep(0.02)
    finally:
        robot.stop_motion()
        if key in ("q", "e"):
            robot.z_actuator.stop_position_controller()


def check_lift(robot, drive_factory, report):
    def position():
        value = float(robot.z_actuator.read_position())
        if not -100 <= value <= 100:
            raise RuntimeError("Invalid lift position")
        return value

    # Full calibration parks at the top. Discard filtered samples from
    # before the endpoint sweep before choosing the first lift direction.
    robot.z_actuator.sensor.reset_position_filter()
    for key in ("e", "q") if position() > 0 else ("q", "e"):
        report("Lift · " + ("up" if key == "q" else "down"))
        before = position()
        pulse(robot, drive_factory, key, 0.30)
        time.sleep(0.15)
        travel = (position() - before) * (1 if key == "q" else -1)
        if not 0.5 <= travel <= 15:
            raise RuntimeError("Lift feedback did not match the requested movement")


def check_imu(imu):
    for _ in range(3):
        if not imu.read().valid:
            raise RuntimeError("Invalid IMU sample")
        time.sleep(0.05)


def run_qa(robot, imu, drive_factory, report):
    caps = robot.control_capabilities()
    if (
        not caps["base_ready"]
        or not caps["lift_ready"]
        or caps["joint_units"] != "normalized"
    ):
        raise RuntimeError("Check the base, lift and arm configuration")
    report("Checking IMU")
    check_imu(imu)
    calibrate(robot, False, report)
    calibrate(robot, True, report)
    for side in ("left", "right"):
        check_arm(robot, side, report)
    check_lift(robot, drive_factory, report)
    for key in DIRECTIONS:
        report("Drive · " + key.upper())
        pulse(robot, drive_factory, key, 0.18)
        time.sleep(0.25)
    report("Verifying IMU")
    check_imu(imu)


def interrupt(*_):
    raise KeyboardInterrupt


def main(mode, channel):
    def report(stage, error=""):
        channel.send(json.dumps({"stage": stage, "error": error}).encode())

    signal.signal(signal.SIGTERM, interrupt)
    signal.signal(signal.SIGINT, interrupt)
    report("Connecting to hardware")
    from lerobot_robot_sourccey.robots.sourccey.host_runtime import (
        KioskDrive,
        Sourccey,
        SourcceyConfig,
    )

    robot = Sourccey(SourcceyConfig(id="sourccey", cameras={}))
    try:
        with ExitStack() as cleanup:
            cleanup.callback(robot.disconnect)
            cleanup.callback(robot.disable_arm_torque)
            cleanup.callback(robot.stop_motion)
            robot.connect(calibrate=False)
            if mode == "qa":
                from lerobot_robot_sourccey.sensors.imu import (
                    AdafruitLSM6DSOXLIS3MDLIMU,
                    IMUConfig,
                )

                imu = AdafruitLSM6DSOXLIS3MDLIMU(IMUConfig())
                cleanup.callback(imu.disconnect)
                imu.connect()
                run_qa(robot, imu, KioskDrive, report)
            else:
                calibrate(robot, mode == "full", report)
            report("Stopping and releasing hardware")
    except Exception as exc:
        report("", str(exc)[:160] or "Hardware check failed")
        raise
    report("Complete")


if __name__ == "__main__":
    job, fd = sys.argv[1:]
    if job not in {"calibrate", "full", "qa"}:
        raise SystemExit("Unknown job")
    with socket.socket(fileno=int(fd)) as channel:
        channel.settimeout(2)
        if channel.recv(1) != b"1":
            raise SystemExit("Missing operator confirmation")
        main(job, channel)
