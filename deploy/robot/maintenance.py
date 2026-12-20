"""Exclusive maintenance worker. Only the supervisor selects and starts a job."""

import base64
import json
import signal
import socket
import sys
import time
from contextlib import ExitStack

MOTION = ("calibration", "arms", "lift", "wheels")
SENSORS = ("battery", "audio", "lidar", "cameras")
SECTIONS = (*MOTION, "imu", *SENSORS)


def test_section(name, test, report):
    report("", section=name, outcome="running")
    try:
        test()
    except Exception as exc:
        report("", section=name, outcome="failed", reason=str(exc)[:160])
        raise
    report("", section=name, outcome="passed")


JOINTS = (
    "shoulder_pan",
    "shoulder_lift",
    "elbow_flex",
    "wrist_flex",
    "wrist_roll",
    "gripper",
)
DIRECTIONS = {
    "w": "Forward",
    "s": "Backward",
    "a": "Strafe left",
    "d": "Strafe right",
    "z": "Turn left",
    "x": "Turn right",
}


def calibrate_side(robot, side, full):
    arm = getattr(robot, side + "_arm")
    arm.auto_calibrate(reverse=side == "right", full_reset=full)
    if not arm.is_calibrated:
        raise RuntimeError(
            f"{side.capitalize()} arm calibration did not match the motors"
        )


def calibrate(robot, full, report):
    if not robot.control_capabilities()["lift_ready"]:
        raise RuntimeError("Lift unavailable. Check the actuator and position sensor.")
    report("Finding lift limits" if full else "Checking lift calibration")
    if robot.z_actuator.calibrator.auto_calibrate(full_reset=full) is None:
        raise RuntimeError("Lift calibration failed")
    for side in ("left", "right"):
        name = "Full reset" if full else "Standard calibration"
        report(f"{name} · {side} arm")
        if not full:
            calibrate_side(robot, side, False)
            continue
        driver = getattr(robot, side + "_arm").calibrator
        previous = driver.checkpoint
        last_stage = None

        def checkpoint(stage):
            nonlocal last_stage
            if stage != last_stage:
                report(f"Full reset · {side} arm · {stage}")
                last_stage = stage

        try:
            driver.checkpoint = checkpoint
            calibrate_side(robot, side, True)
        except Exception as exc:
            raise RuntimeError(f"{side.capitalize()} arm · {exc}") from exc
        finally:
            driver.checkpoint = previous


def encoder_pose(robot):
    # Remove the homing offset before comparing poses. The shoulder frame
    # can change between passes even though the physical pose is identical.
    result = {}
    for side in ("left", "right"):
        arm = getattr(robot, side + "_arm")
        positions = arm.bus.sync_read("Present_Position", normalize=False)
        for joint in JOINTS:
            raw = positions[joint]
            if type(raw) is not int or not 0 <= raw < 4096:
                raise RuntimeError(f"Invalid {side} {joint} encoder reading")
            result[side, joint] = (raw + arm.calibration[joint].homing_offset) % 4096
    return result


def verify_return(robot, start):
    current = encoder_pose(robot)
    for joint, origin in start.items():
        # Allow a small settling error, never re-home an arm left mid-sweep.
        if abs((current[joint] - origin + 2048) % 4096 - 2048) > 45:
            raise RuntimeError(f"{' '.join(joint)} did not return to the starting pose")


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
        sample = imu.read()
        if not sample.valid:
            raise RuntimeError("Invalid IMU sample")
        time.sleep(0.05)
    return sample


def check_camera(name, config, report):
    import cv2

    label = name.replace("_", " ").title()
    report(f"Camera · {label}")
    cap = cv2.VideoCapture(str(config.index_or_path), cv2.CAP_V4L2)
    try:
        if not cap.isOpened():
            raise RuntimeError(f"Cannot open {label} camera")
        cap.set(cv2.CAP_PROP_FRAME_WIDTH, config.width)
        cap.set(cv2.CAP_PROP_FRAME_HEIGHT, config.height)
        cap.set(cv2.CAP_PROP_BUFFERSIZE, 1)
        start = time.monotonic()
        frames = 0
        while time.monotonic() - start < 3:
            ok, frame = cap.read()
            if not ok or frame is None or not frame.size:
                raise RuntimeError(f"No frame from {label} camera")
            thumb = cv2.resize(frame, (240, 180), interpolation=cv2.INTER_AREA)
            ok, jpeg = cv2.imencode(".jpg", thumb, [cv2.IMWRITE_JPEG_QUALITY, 60])
            if not ok or jpeg.size > 42000:
                raise RuntimeError("Cannot encode camera preview")
            frames += 1
            report(f"Camera · {label}", image=base64.b64encode(jpeg).decode("ascii"))
            time.sleep(0.18)
        if frames < 3:
            raise RuntimeError(f"Insufficient frames from {label}")
    finally:
        cap.release()


def check_lidar(report):
    from lerobot_robot_sourccey.sensors.lidar.ld19 import LD19Reader

    report("LiDAR · reading front scanner")
    reader = LD19Reader()
    try:
        reader.connect()
        for _ in range(10):
            scan = reader.read_scan(timeout_s=1)
            points = scan.valid_points
            if not points:
                raise RuntimeError("No valid LiDAR returns")
            report(
                "LiDAR · front scanner",
                detail=f"{len(points)} returns · {scan.rotation_hz:.1f} Hz",
                points=[
                    [round(p.angle_deg, 1), round(p.distance_m, 3)]
                    for p in points[:: max(1, len(points) // 150)]
                ],
            )
            time.sleep(0.2)
    finally:
        reader.disconnect()


def check_sensors(config, report, section=None):
    def battery():
        from lerobot_robot_sourccey.battery.battery import get_battery_data

        report("Battery · reading gauge")
        voltage = get_battery_data().voltage
        if not 6 <= voltage <= 18:
            raise RuntimeError("Invalid pack voltage")
        report("Battery · pack voltage", detail=f"{voltage:.2f} V")
        time.sleep(1)

    def audio():
        from pathlib import Path
        from lerobot_robot_sourccey.robots.sourccey.modules.events.devices import resolve_device

        profile = json.loads(Path("/etc/sourccey-kiosk/events.json").read_text())
        for name, direction in (("speaker", "playback"), ("microphone", "capture")):
            device, error = resolve_device(profile[name + "_devices"][name], direction)
            if not device:
                raise RuntimeError(error or f"Missing {name}")
            report(
                f"Audio · {name} connected",
                detail="Device check only · use Audio to test sound",
            )
            time.sleep(1)

    def cameras():
        failures = []
        for name in ("front_left", "front_right", "front_bottom", "wrist_left", "wrist_right"):
            try:
                check_camera(name, config.cameras[name], report)
            except Exception as exc:
                failures.append(f"{name} · {exc}")
                report(f"{name} · failed", detail=str(exc)[:120])
                time.sleep(1)
        if failures:
            raise RuntimeError("; ".join(failures))

    checks = dict(battery=battery, audio=audio, lidar=lambda: check_lidar(report), cameras=cameras)
    failures = []
    for name in (section,) if section else SENSORS:
        try:
            test_section(name, checks[name], report)
        except Exception as exc:
            failures.append(f"{name} · {exc}")
            report(f"{name} · failed", detail=str(exc)[:120])
            time.sleep(1)
    if failures:
        raise RuntimeError("; ".join(failures))


def run_qa(robot, imu, drive_factory, report, section=None):
    if section is not None and section not in SECTIONS:
        raise ValueError("Unknown QA section")
    def calibration():
        calibrate(robot, False, lambda stage: report("1/3 · Standard · " + stage))
        origin = encoder_pose(robot)
        calibrate(robot, True, lambda stage: report("2/3 · Advanced · " + stage))
        report("Verifying both arms returned to the starting pose")
        verify_return(robot, origin)
        calibrate(robot, False, lambda stage: report("3/3 · Standard · " + stage))
        robot.disable_arm_torque()

    def arms():
        for side in ("left", "right"):
            check_arm(robot, side, report)
        robot.disable_arm_torque()

    def wheels():
        for index, (key, direction) in enumerate(DIRECTIONS.items(), 1):
            report(f"Wheels {index}/6 · {direction}", detail="Watch the wheels to verify rotation")
            pulse(robot, drive_factory, key, 0.18)
            time.sleep(0.65)

    def verify_imu():
        report("Verifying IMU")
        sample = check_imu(imu)
        report("IMU · acceleration",
               detail=" · ".join(f"{n:.2f}" for n in sample.accel_m_s2) + " m/s²")
        time.sleep(1.5)

    if section == "imu":
        test_section("imu", verify_imu, report)
        return
    if section in SENSORS:
        raise ValueError("Sensor tests do not use motion hardware")
    caps = robot.control_capabilities()
    if ((section in (None, "wheels") and not caps["base_ready"])
        or (section in (None, "lift", "calibration") and not caps["lift_ready"])
        or (section in (None, "arms", "calibration") and caps["joint_units"] != "normalized")):
        raise RuntimeError("Check the base, lift and arm configuration")
    report("Checking IMU")
    test_section("imu", lambda: check_imu(imu), report)
    checks = dict(calibration=calibration, arms=arms,
                  lift=lambda: check_lift(robot, drive_factory, report), wheels=wheels)
    for name in (section,) if section else MOTION:
        test_section(name, checks[name], report)
    if not section:
        test_section("imu", verify_imu, report)


def interrupt(*_):
    raise KeyboardInterrupt


def main(mode, channel, section=None):
    def report(stage, error="", **extra):
        channel.send(json.dumps({"stage": stage, "error": error, **extra}).encode())

    signal.signal(signal.SIGTERM, interrupt)
    signal.signal(signal.SIGINT, interrupt)
    report("Connecting to hardware")
    from lerobot_robot_sourccey.robots.sourccey.host_runtime import (
        KioskDrive,
        Sourccey,
        SourcceyConfig,
    )

    try:
        with ExitStack() as cleanup:
            robot = None
            if section is None or section in MOTION:
                robot = Sourccey(SourcceyConfig(id="sourccey", cameras={}))
                cleanup.callback(robot.disconnect)
                cleanup.callback(robot.disable_arm_torque)
                cleanup.callback(robot.stop_motion)
                robot.connect(calibrate=False)
            if mode != "qa":
                calibrate(robot, mode == "full", report)
            elif section in SENSORS:
                check_sensors(SourcceyConfig(id="sourccey") if section == "cameras" else None, report, section)
            else:
                from lerobot_robot_sourccey.sensors.imu import (
                    AdafruitLSM6DSOXLIS3MDLIMU,
                    IMUConfig,
                )

                imu = AdafruitLSM6DSOXLIS3MDLIMU(IMUConfig())
                cleanup.callback(imu.disconnect)
                imu.connect()
                run_qa(robot, imu, KioskDrive, report, section)
                if section is None:
                    check_sensors(SourcceyConfig(id="sourccey"), report)
            report("Stopping and releasing hardware")
    except Exception as exc:
        report("", str(exc)[:160] or "Hardware check failed")
        raise
    report("Complete")


if __name__ == "__main__":
    job, fd, *args = sys.argv[1:]
    if args and (len(args) != 1 or job != "qa" or args[0] not in SECTIONS):
        raise SystemExit("Invalid QA section")
    if job not in {"calibrate", "full", "qa"}:
        raise SystemExit("Unknown job")
    with socket.socket(fileno=int(fd)) as channel:
        channel.settimeout(2)
        if channel.recv(1) != b"1":
            raise SystemExit("Missing operator confirmation")
        main(job, channel, args[0] if args else None)
