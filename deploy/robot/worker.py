# Copyright 2025 The HuggingFace Inc. team and Vulcan Robotics, Inc.
# Adapted from Apache-2.0 sourccey_host.py to publish local status, separate
# local and remote control, and end sessions on command loss.
"""One explicit hardware session. Never restarted independently."""

import json
import math
import os
import signal
import socket
import sys
import time
from contextlib import ExitStack
from pathlib import Path


class Hold:
    """Expiry permanently closes that press, including delayed renewals."""

    def __init__(self):
        self.last = 0
        self.until = 0.0
        self.key = ""
        self.speed = 0

    def current(self, now):
        if now >= self.until:
            self.key = ""
        return self.key

    def accept(self, packet, now):
        key, until, press, speed, begin = packet
        active = self.current(now)
        if not key:
            self.last = max(self.last, press)
            self.key = ""
        elif (
            (
                (begin and press > self.last)
                or (not begin and press == self.last and active == key)
            )
            and speed in (0, 1, 2)
            and now < until <= now + 0.36
        ):
            self.last, self.key, self.until, self.speed = press, key, until, speed


def publish(robot, telemetry):
    path = Path("/run/sourccey-host/sample")
    battery = telemetry["battery"]
    sample = dict(
        pid=os.getpid(),
        at=time.monotonic(),
        capabilities=robot.control_capabilities(),
        cameras={k: v.get("healthy", False) for k, v in robot._camera_health.items()},
        imu=telemetry["imu"]["healthy"],
        lidar=telemetry["lidar"]["healthy"],
        battery=battery if battery["healthy"] else None,
    )
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps(sample, allow_nan=False))
    temp.replace(path)


def local(robot, monitor):
    from lerobot_robot_sourccey.robots.sourccey.sourccey_client import (
        SourcceyClient,
        SourcceyClientConfig,
    )

    # Reuse the package's speed and lift mapping only. No network client connects.
    mapping = SourcceyClient(
        SourcceyClientConfig(id="sourccey", remote_ip="127.0.0.1", cameras={})
    )
    channel = socket.socket(fileno=int(os.environ["KIOSK_FD"]))
    channel.setblocking(False)
    hold = Hold()
    previous = ""
    last_sample = 0.0
    while True:
        start = time.monotonic()
        if previous and not hold.current(start):
            robot.stop_motion()
            previous = ""
        while True:
            try:
                packet = channel.recv(2048)
            except BlockingIOError:
                break
            hold.accept(json.loads(packet), time.monotonic())
        key = hold.current(time.monotonic())
        if (
            previous
            and previous != key
            and (not key or key in ("q", "e") or previous in ("q", "e"))
        ):
            robot.stop_motion()
        # Reuse the desktop mapper every tick, including while released. Its
        # virtual velocity decays normally while the hardware stop stays immediate.
        if previous != key:
            mapping._z_pos_cmd_initialized = False
        if key:
            mapping.speed_index = hold.speed
        lift = key in ("q", "e")
        if key:
            caps = robot.control_capabilities()
            if not caps["lift_ready" if lift else "base_ready"]:
                raise RuntimeError("Axis unavailable")
        position = float(robot.z_actuator.read_position()) if lift else None
        if lift and not math.isfinite(position):
            raise ValueError("No lift position")
        action = mapping._from_keyboard_to_base_action([key] if key else [], position)
        if key:
            command = {
                k: v
                for k, v in action.items()
                if k == "z.pos" and lift or k.endswith(".vel")
            }
            if not hold.current(time.monotonic()) or not robot.send_action(command):
                raise RuntimeError("Drive input expired or failed")
            robot.update()
        previous = key
        if start - last_sample > 0.3:
            publish(robot, monitor.snapshot())
            last_sample = start
        time.sleep(max(0, 1 / 30 - (time.monotonic() - start)))


def remote(robot, config, monitor, stack):
    import zmq
    from lerobot_robot_sourccey.robots.sourccey.sourccey_host import (
        SourcceyHost,
        poll_relay,
        sourccey_pb2,
        start_relay,
        stop_relay,
    )

    host = SourcceyHost(config)
    stack.callback(host.disconnect)
    host.zmq_observation_socket.setsockopt(zmq.LINGER, 0)
    relay = start_relay(config)
    stack.callback(stop_relay, relay)
    last_command = None
    last_sample = last_frame = 0.0
    frames = {}
    while True:
        start = time.monotonic()
        if (
            last_command is not None
            and start - last_command > config.watchdog_timeout_ms / 1000
        ):
            robot.stop_motion()
            raise RuntimeError("Control timed out. Start a new workstation session.")
        poll_relay(relay)
        try:
            raw = host.zmq_cmd_socket.recv(zmq.NOBLOCK)
        except zmq.Again:
            raw = None
        if raw is not None:
            msg = sourccey_pb2.SourcceyRobotAction.FromString(raw)
            if (
                not msg.expires_at_unix_ms
                or 0 < msg.expires_at_unix_ms - time.time() * 1000 <= 5000
            ):
                action = robot.protobuf_converter.protobuf_to_action(msg)
                if not robot.send_action(action):
                    raise RuntimeError("Command failed")
                robot.update()
                last_command = time.monotonic()
        obs = robot.get_observation()
        if not obs:
            raise RuntimeError("No robot observation")
        telemetry = monitor.snapshot()
        telemetry.update(
            cameras=dict(robot._camera_health),
            capabilities=robot.control_capabilities(),
            host_time_ms=int(time.time() * 1000),
        )
        obs["telemetry"] = telemetry
        if start - last_sample > 0.3:
            publish(robot, telemetry)
            last_sample = start
        timestamps = {
            k: getattr(cam, "latest_timestamp", None)
            for k, cam in robot.cameras.items()
        }
        if (
            timestamps != frames or start - last_frame >= 0.1
        ) and host.zmq_observation_socket.poll(0, zmq.POLLOUT):
            state = robot.protobuf_converter.observation_to_protobuf(obs)
            try:
                host.zmq_observation_socket.send(state.SerializeToString(), zmq.NOBLOCK)
            except zmq.Again:
                pass
            frames, last_frame = timestamps, start
        time.sleep(max(0, 1 / config.max_loop_freq_hz - (time.monotonic() - start)))


def main(mode):
    from lerobot_robot_sourccey.robots.sourccey.sourccey_host import (
        Sourccey,
        SourcceyConfig,
        SourcceyHostConfig,
        TelemetryMonitor,
        silence_camera_warnings_for_host,
    )

    silence_camera_warnings_for_host()
    config = SourcceyHostConfig()
    robot = Sourccey(
        SourcceyConfig(
            id="sourccey",
            wheel_soft_start_enabled=False,
            **({"cameras": {}} if mode == "local" else {}),
        )
    )
    with ExitStack() as stack:
        stack.callback(robot.disconnect)
        robot.connect(calibrate=False)
        robot.stop_motion()
        caps = robot.control_capabilities()
        if not all(caps["arms"][side]["ready"] for side in ("left", "right")):
            raise RuntimeError("Verify calibration on both arms before starting")
        monitor = TelemetryMonitor(
            lidar_enabled=config.lidar_observations_enabled,
            imu_enabled=config.imu_observations_enabled,
            battery_enabled=config.battery_observations_enabled,
            lidar_device=config.lidar_device,
        )
        stack.callback(monitor.stop)
        monitor.start()
        try:
            if mode == "local":
                local(robot, monitor)
            elif mode == "remote":
                remote(robot, config, monitor, stack)
        finally:
            robot.stop_motion()


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    main(sys.argv[1])
