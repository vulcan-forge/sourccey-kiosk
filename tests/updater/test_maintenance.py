"""Hardware-free exercises of the physical QA sequence and supervisor lease."""

import json
import os
import signal
import socket
import sys
import tempfile
import time
import unittest
from types import SimpleNamespace
from pathlib import Path
from unittest.mock import Mock, call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/robot"))
import maintenance
import manager


class Maintenance(unittest.TestCase):
    def setUp(self):
        self.robot = robot = Mock()
        robot.control_capabilities.return_value = dict(
            lift_ready=True, base_ready=True, joint_units="normalized"
        )
        self.position = 0
        self.directions = []
        self.positions = {}
        for side in ("left", "right"):
            arm = getattr(robot, side + "_arm")
            arm.is_calibrated = True
            position = {joint + ".pos": 0 for joint in maintenance.JOINTS}
            self.positions[side] = position
            arm.get_observation.return_value = position

        def action(data):
            for key, value in data.items():
                if key.endswith(".pos"):
                    side, joint = key.split("_", 1)
                    self.positions[side][joint] = value
            return data

        robot.send_action.side_effect = action
        robot.z_actuator.read_position.side_effect = lambda: self.position
        self.imu = Mock()
        self.imu.read.return_value.valid = True
        self.imu.read.return_value.accel_m_s2 = (0, 0, 9.8)
        for arm in (robot.left_arm, robot.right_arm):
            arm.calibration = {
                j: SimpleNamespace(homing_offset=0) for j in maintenance.JOINTS
            }
            arm.bus.sync_read.return_value = dict.fromkeys(maintenance.JOINTS, 2047)
        self.now = 0

        def advance(delta):
            self.now += delta

        self.enterContext(
            patch.object(
                maintenance, "time", Mock(monotonic=lambda: self.now, sleep=advance)
            )
        )

    def drive(self, robot):
        drive = Mock()

        def accept(packet, start):
            key, until, press, speed, begin = packet
            self.assertEqual(speed, 0)
            self.assertLessEqual(until - start, 0.31)
            self.directions.append(key)
            drive.hold.current.return_value = key
            if key in ("q", "e"):
                self.position += 4 if key == "q" else -4

        drive.hold.accept.side_effect = accept
        return drive

    def test_selected_motion_does_not_recalibrate_or_drive_other_sections(self):
        report = Mock()
        maintenance.run_qa(self.robot, self.imu, self.drive, report, "wheels")
        self.assertEqual(self.directions, list("wsadzx"))
        self.robot.left_arm.auto_calibrate.assert_not_called()
        self.robot.send_action.assert_not_called()
        report.assert_any_call("", section="wheels", outcome="passed")

    def test_camera_roles_follow_the_robot_usb_ports(self):
        import re

        rules = Path(maintenance.__file__).with_name("99-robot-hardware-ports.rules").read_text()
        ports = re.findall(r'ID_PATH\}=="([^"]+)".*SYMLINK\+="camera([^"]+)"', rules)
        self.assertEqual(len(ports), 5)
        self.assertEqual(dict(ports), {
            "platform-xhci-hcd.0-usb-0:1:1.0": "FrontRight",
            "platform-xhci-hcd.0-usb-0:2:1.0": "WristLeft",
            "platform-xhci-hcd.1-usb-0:1:1.0": "WristRight",
            "platform-xhci-hcd.1-usb-0:2:1.0": "FrontLeft",
            "platform-1000110000.pcie-pci-0001:01:00.0-usb-0:1.2.1:1.0": "FrontBottom",
        })

    def test_lidar_skips_other_sensors_and_reports_failure(self):
        report = Mock()
        with patch.object(maintenance, "check_lidar", side_effect=RuntimeError("offline")):
            with self.assertRaisesRegex(RuntimeError, "offline"):
                maintenance.check_sensors(None, report, "lidar")
        report.assert_any_call("", section="lidar", outcome="failed", reason="offline")

    def test_imu_needs_no_robot(self):
        maintenance.run_qa(None, self.imu, None, Mock(), "imu")
        self.assertEqual(self.imu.read.call_count, 3)

    def test_all_controls_verified_and_returned_to_start(self):
        maintenance.run_qa(self.robot, self.imu, self.drive, Mock())
        self.assertEqual(
            self.directions,
            ["q", "e", "w", "s", "a", "d", "z", "x"],
        )
        self.assertEqual(self.robot.stop_motion.call_count, 8)
        self.assertEqual(self.imu.read.call_count, 6)
        for side, joints in self.positions.items():
            self.assertEqual(set(joints.values()), {0})
            for name in joints:
                self.assertTrue(
                    any(
                        c.args[0].get(side + "_" + name) == 4
                        for c in self.robot.send_action.call_args_list
                    )
                )
            self.assertEqual(
                getattr(self.robot, side + "_arm").auto_calibrate.call_args_list,
                [
                    call(reverse=side == "right", full_reset=full)
                    for full in (False, True, False)
                ],
            )

    def test_failed_return_blocks_rehoming_and_drive(self):
        arm = self.robot.right_arm
        origin = arm.bus.sync_read.return_value
        arm.bus.sync_read.side_effect = [origin, dict(origin, gripper=2300)]
        with self.assertRaisesRegex(RuntimeError, "gripper did not return"):
            maintenance.run_qa(self.robot, self.imu, self.drive, Mock())
        self.assertEqual(arm.auto_calibrate.call_count, 2)
        self.robot.send_action.assert_not_called()
        self.assertFalse(self.directions)

    def test_pose_compares_physical_angles_across_recenter(self):
        origin = maintenance.encoder_pose(self.robot)
        arm = self.robot.right_arm
        arm.calibration["shoulder_lift"].homing_offset = 123
        arm.bus.sync_read.return_value["shoulder_lift"] -= 123
        maintenance.verify_return(self.robot, origin)

    def test_reset_completes_left_before_right(self):
        order = []
        self.robot.left_arm.auto_calibrate.side_effect = lambda **kw: order.append("left")
        self.robot.right_arm.auto_calibrate.side_effect = lambda **kw: order.append("right")
        maintenance.calibrate(self.robot, True, Mock())
        self.assertEqual(order, ["left", "right"])

    def test_failed_left_verification_never_starts_right(self):
        self.robot.left_arm.is_calibrated = False
        with self.assertRaisesRegex(RuntimeError, "Left arm"):
            maintenance.calibrate(self.robot, True, Mock())
        self.robot.right_arm.auto_calibrate.assert_not_called()

    def test_no_motion_on_invalid_imu_or_stalled_arm(self):
        self.imu.read.return_value.valid = False
        with self.assertRaisesRegex(RuntimeError, "IMU"):
            maintenance.run_qa(self.robot, self.imu, self.drive, Mock())
        self.robot.send_action.assert_not_called()
        self.imu.read.return_value.valid = True
        self.robot.send_action.side_effect = None
        with self.assertRaisesRegex(RuntimeError, "shoulder_pan"):
            maintenance.run_qa(self.robot, self.imu, self.drive, Mock())
        self.assertFalse(self.directions)

    def test_lift_without_feedback_blocks_drive(self):
        self.robot.z_actuator.read_position.return_value = 0
        self.robot.z_actuator.read_position.side_effect = None
        with self.assertRaisesRegex(RuntimeError, "Lift feedback"):
            maintenance.run_qa(self.robot, self.imu, self.drive, Mock())
        self.assertEqual(self.directions, ["q"])
        self.robot.z_actuator.stop_position_controller.assert_called_once()

    def test_full_requires_lift_and_checks_both_arms(self):
        self.robot.z_actuator.calibrator.auto_calibrate.return_value = None
        with self.assertRaisesRegex(RuntimeError, "Lift calibration"):
            maintenance.calibrate(self.robot, True, Mock())
        self.robot.left_arm.auto_calibrate.assert_not_called()
        self.robot.z_actuator.calibrator.auto_calibrate.return_value = Mock()
        maintenance.calibrate(self.robot, True, Mock())
        self.robot.right_arm.auto_calibrate.assert_called_once_with(
            reverse=True, full_reset=True
        )

    def test_interrupted_pulse_stops_outputs(self):
        drive = self.drive(self.robot)
        drive.tick.side_effect = KeyboardInterrupt
        with self.assertRaises(KeyboardInterrupt):
            maintenance.pulse(self.robot, lambda _: drive, "w", 0.18)
        self.robot.stop_motion.assert_called_once()


class Supervisor(unittest.TestCase):
    def setUp(self):
        self.host = manager.Supervisor()
        self.host.auto_observe = False
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        lock = root / "lock"
        lock.touch()
        self.enterContext(patch.object(manager, "LOCK", lock))
        self.enterContext(patch.object(manager, "RUN", root))
        self.enterContext(patch.dict(os.environ, KIOSK_PYTHON=sys.executable))
        self.child = Mock(pid=100, poll=Mock(return_value=None))

        def launch(*args, pass_fds, **kwargs):
            self.channel = socket.fromfd(pass_fds[0], socket.AF_UNIX, socket.SOCK_DGRAM)
            self.channel.settimeout(0.2)
            self.addCleanup(self.channel.close)
            return self.child

        self.launch = self.enterContext(
            patch.object(manager.subprocess, "Popen", side_effect=launch)
        )
        self.request = dict(
            op="qa",
            epoch=self.host.epoch,
            confirmed=True,
            poseReady=True,
            motionReady=True,
            resetAcknowledged=True,
        )

    def start(self):
        session = self.host.handle(self.request)["session"]
        self.addCleanup(self.host.channel.close)
        self.addCleanup(self.host.lock.close)
        return dict(op="maintenancePulse", session=session)

    def test_invalid_section_or_unconfirmed_motion_cannot_launch(self):
        for name in (None, "invalid", "wheels", "lift", "arms", "calibration"):
            with self.assertRaises(ValueError):
                self.host.handle(dict(self.request, op="qaSection", section=name, motionReady=False))
        with self.assertRaises(ValueError):
            self.host.handle(dict(self.request, section="battery"))
        self.launch.assert_not_called()

    def test_single_sensor_survives_handoff_and_preserves_previous_results(self):
        self.host.qa_results["audio"] = {"result": "failed"}
        self.observe({"actions_enabled": False})
        self.request.update(op="qaSection", section="lidar", poseReady=False, motionReady=False,
                            resetAcknowledged=False)
        pulse = self.start()
        self.child.poll.return_value = 0
        self.host.handle(pulse)
        self.addCleanup(self.host.channel.close)
        self.addCleanup(self.host.lock.close)
        self.assertEqual(self.launch.call_args.args[0][-1], "lidar")
        self.channel.send(json.dumps(dict(stage="Complete", error="", section="lidar", outcome="passed")).encode())
        results = self.host.status()["qa_results"]
        self.assertEqual(results["lidar"]["result"], "passed")
        self.assertEqual(results["audio"]["result"], "failed")

    def test_pose_motion_and_fresh_epoch_required(self):
        for key in (
            "confirmed",
            "poseReady",
            "motionReady",
            "resetAcknowledged",
            "epoch",
        ):
            with self.assertRaises(ValueError):
                self.host.handle({k: v for k, v in self.request.items() if k != key})
        self.launch.assert_not_called()

    def observe(self, control):
        self.host.start("observe")
        self.addCleanup(self.host.channel.close)
        self.addCleanup(self.host.lock.close)
        (manager.RUN / "sample").write_text(
            json.dumps(dict(pid=100, at=time.monotonic(), control=control))
        )
        self.request["epoch"] = self.host.epoch

    def test_repeat_during_restart_requires_fresh_control_and_pulse(self):
        self.observe({"actions_enabled": False})
        (manager.RUN / "sample").unlink()
        self.host.maintenance = dict(job="calibrate", result="passed")
        self.assertTrue(self.host.status()["maintenance_starting"])
        pulse = self.start()
        self.host.handle(pulse)
        self.child.send_signal.assert_not_called()
        (manager.RUN / "sample").write_text(
            json.dumps(dict(pid=100, at=time.monotonic(), control={"actions_enabled": False}))
        )
        self.host.handle(pulse)
        self.child.send_signal.assert_called_once_with(signal.SIGTERM)
        self.launch.assert_called_once()

    def test_handoff_requires_live_pulse_after_observation_release(self):
        self.observe({"actions_enabled": False, "owner": None})
        pulse = self.start()
        self.child.send_signal.assert_called_once_with(signal.SIGTERM)
        self.host.handle(pulse)
        self.launch.assert_called_once()
        self.child.poll.return_value = 0
        self.host.tick()
        self.launch.assert_called_once()
        self.host.handle(pulse)
        self.addCleanup(self.host.channel.close)
        self.addCleanup(self.host.lock.close)
        self.assertEqual(self.channel.recv(1), b"1")
        self.assertEqual(self.host.mode, "qa")
        self.channel.send(b'{"stage":"Complete","error":""}')
        self.host.tick()
        self.addCleanup(self.host.channel.close)
        self.addCleanup(self.host.lock.close)
        self.assertEqual(self.host.mode, "observe")
        self.assertEqual(self.host.maintenance["result"], "passed")
        self.assertFalse(self.host.transition)

    def test_cancel_before_handoff_rejects_late_pulses(self):
        self.observe({"actions_enabled": False})
        pulse = self.start()
        self.host.handle(dict(pulse, op="stop"))
        self.child.poll.return_value = 0
        with self.assertRaises(ValueError):
            self.host.handle(pulse)
        self.launch.assert_called_once()
        self.assertEqual(self.host.maintenance["result"], "cancelled")

    def test_occupied_observations_never_yield_to_maintenance(self):
        self.observe({"actions_enabled": False, "owner": "workstation"})
        with self.assertRaises(ValueError):
            self.host.handle(self.request)
        self.child.send_signal.assert_not_called()

    def test_lost_screen_during_handoff_never_starts_job(self):
        self.observe({"actions_enabled": False})
        pulse = self.start()
        self.host.pulse_deadline = time.monotonic() - 1
        with self.assertRaises(ValueError):
            self.host.handle(pulse)
        self.launch.assert_called_once()
        self.assertEqual(self.host.maintenance["result"], "cancelled")

    def test_handoff_rejects_uncertain_actions_or_owner(self):
        self.observe({})
        with self.assertRaises(ValueError):
            self.host.handle(self.request)
        self.child.send_signal.assert_not_called()

    def test_expiry_cannot_be_renewed_and_never_passes(self):
        pulse = self.start()
        with self.assertRaises(ValueError):
            self.host.handle(dict(pulse, session="stale"))
        self.host.handle(pulse)
        self.assertEqual(self.channel.recv(1), b"1")
        self.host.pulse_deadline = time.monotonic() - 1
        with self.assertRaises(ValueError):
            self.host.handle(pulse)
        self.child.send_signal.assert_called_once_with(signal.SIGINT)
        self.child.poll.return_value = 0
        self.assertEqual(self.host.status()["maintenance"]["result"], "cancelled")

    def test_qa_frames_only_go_to_leased_screen(self):
        pulse = self.start()
        self.host.handle(pulse)
        self.channel.recv(1)
        frame = "x" * 18000
        self.channel.send(
            json.dumps(dict(stage="Camera", error="", image=frame)).encode()
        )
        self.assertNotIn(frame, json.dumps(self.host.status()))
        with self.assertRaises(ValueError):
            self.host.handle(dict(pulse, session="stale"))
        self.assertEqual(self.host.handle(pulse), dict(image=frame, stage="Camera"))
        self.channel.send(json.dumps(dict(stage="Complete", error="")).encode())
        self.child.poll.return_value = 0
        self.assertEqual(self.host.status()["maintenance"]["result"], "passed")
        self.assertFalse(self.host.preview)

    def test_pass_requires_completion_and_clean_exit(self):
        self.start()
        self.channel.send(json.dumps(dict(stage="Checking IMU", error="")).encode())
        self.assertEqual(self.host.status()["maintenance"]["stage"], "Checking IMU")
        self.child.poll.return_value = 0
        self.assertEqual(self.host.status()["maintenance"]["result"], "failed")
