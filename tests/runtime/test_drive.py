"""Drive-loop integration checks; run with the pinned robot environment on PYTHONPATH."""

import json
import unittest
from unittest.mock import Mock, patch

from lerobot_robot_sourccey.robots.sourccey import host_runtime as worker
from lerobot_robot_sourccey.robots.sourccey.sourccey_client import (
    SourcceyClient,
    SourcceyClientConfig,
)


class EndOfFrames(Exception):
    pass


class Clock:
    frame = 0

    def now(self):
        return self.frame / 30

    def sleep(self, _duration):
        self.frame += 1


class Channel:
    def __init__(self, clock, keys, speed):
        self.clock, self.keys, self.speed = clock, keys, speed
        self.delivered = -1

    def setblocking(self, _blocking):
        pass

    def recv(self, _size):
        frame = self.clock.frame
        if frame == len(self.keys):
            raise EndOfFrames
        if frame == self.delivered:
            raise BlockingIOError
        self.delivered = frame
        key = self.keys[frame]
        return json.dumps(
            [key, self.clock.now() + 0.3, frame + 1, self.speed, bool(key)]
        ).encode()


class Drive(unittest.TestCase):
    def run_frames(self, keys, speed):
        # Reference calls the unchanged desktop mapper directly. The worker must
        # produce the same commands without clearing its state on a direction change.
        reference_clock = Clock()
        expected = []
        with patch.object(worker.time, "monotonic", reference_clock.now):
            mapping = SourcceyClient(
                SourcceyClientConfig(id="sourccey", remote_ip="127.0.0.1", cameras={})
            )
            mapping.speed_index = speed
            previous = ""
            for frame, key in enumerate(keys):
                reference_clock.frame = frame
                lift = key in ("q", "e")
                if key != previous:
                    mapping._z_pos_cmd_initialized = False
                action = mapping._from_keyboard_to_base_action(
                    list(key) if key else [], 0.0 if lift else None
                )
                previous = key
                if key:
                    expected.append(
                        (
                            frame,
                            {
                                k: v
                                for k, v in action.items()
                                if (lift and k == "z.pos")
                                or (not lift and k.endswith(".vel"))
                            },
                        )
                    )

        clock = Clock()
        actual, stops = [], []
        robot = Mock()
        robot.control_capabilities.return_value = {
            "base_ready": True,
            "lift_ready": True,
        }
        robot.z_actuator.read_position.return_value = 0.0
        robot.send_action.side_effect = lambda command: (
            actual.append((clock.frame, command)) or True
        )
        robot.stop_motion.side_effect = lambda: stops.append(clock.frame)
        wake = Mock()
        wake.wait.side_effect = clock.sleep
        with (
            patch.object(worker.time, "monotonic", clock.now),
            patch.object(worker, "HostWake", return_value=wake),
            self.assertRaises(EndOfFrames),
        ):
            worker.local(robot, Mock(), channel=Channel(clock, keys, speed))
        self.assertEqual(len(actual), len(expected))
        for (frame, action), (expected_frame, expected_action) in zip(actual, expected):
            self.assertEqual(frame, expected_frame)
            for axis, target in expected_action.items():
                self.assertAlmostEqual(action[axis], target)
        return actual, stops

    def test_reversals_match_desktop_mapping_at_all_speeds(self):
        for forward, reverse, axis in [("w", "s", "x.vel"), ("a", "d", "y.vel")]:
            for speed, magnitude in enumerate((0.8, 0.9, 1.0)):
                with self.subTest(axis=axis, speed=speed):
                    actual, stops = self.run_frames([forward] + [reverse] * 24, speed)
                    self.assertAlmostEqual(abs(actual[0][1][axis]), magnitude)
                    self.assertGreater(actual[0][1][axis] * actual[1][1][axis], 0)
                    self.assertLess(actual[0][1][axis] * actual[-1][1][axis], 0)
                    self.assertEqual(stops, [])

    def test_rapid_alternation_and_axis_changes_match_desktop(self):
        for speed in range(3):
            self.run_frames(["a", "d"] * 10 + ["w", "s"] * 10 + ["z", "x"], speed)

    def test_release_stops_immediately_and_idle_does_not_send_motion(self):
        keys = ["a", "d", "", "", "a", "", ""]
        actual, stops = self.run_frames(keys, 1)
        self.assertEqual([frame for frame, _ in actual], [0, 1, 4])
        self.assertIn(2, stops)
        self.assertIn(5, stops)

    def test_lift_only_inputs_do_not_resume_residual_wheel_output(self):
        actual, stops = self.run_frames(["w", "q", "q", "e", "w"], 1)
        for frame, command in actual:
            if frame in (1, 2, 3):
                self.assertEqual(set(command), {"z.pos"})
        self.assertIn(1, stops)
        self.assertIn(4, stops)

    def test_diagonals_match_the_desktop_at_all_speeds(self):
        for speed in range(3):
            actual, stops = self.run_frames(["wa", "wd", "sd", "sa", "", "wa"], speed)
            self.assertNotEqual(actual[0][1]["x.vel"], 0)
            self.assertNotEqual(actual[0][1]["y.vel"], 0)
            self.assertEqual(stops, [4])

    def test_quick_release_and_reverse_keeps_slew(self):
        for forward, reverse, axis in [("w", "s", "x.vel"), ("a", "d", "y.vel")]:
            actual, stops = self.run_frames([forward, "", reverse], 1)
            self.assertEqual(stops, [1])
            self.assertGreater(actual[0][1][axis] * actual[1][1][axis], 0)

    def test_event_driven_changes_match_desktop_slew_at_irregular_times(self):
        events = [
            (0.0, "w"),
            (0.005, "s"),
            (0.006, "w"),
            (0.010, "wa"),
            (0.020, ""),
            (0.024, "s"),
            (0.050, ""),
        ]
        ticks = sorted(set([at for at, _ in events] + [1 / 30, 2 / 30]))
        for speed in range(3):
            now = [0.0]
            last_delivered = [-1]
            actual, stops, expected = [], [], []
            robot = Mock()
            robot.control_capabilities.return_value = {
                "base_ready": True,
                "lift_ready": True,
            }
            robot.send_action.side_effect = lambda command: (
                actual.append((now[0], command)) or True
            )
            robot.stop_motion.side_effect = lambda: stops.append(now[0])

            class Input:
                def setblocking(self, _):
                    pass

                def recv(self, _):
                    if now[0] >= 0.07:
                        raise EndOfFrames
                    pending = [
                        (i, key)
                        for i, (at, key) in enumerate(events)
                        if at <= now[0] + 1e-9 and i > last_delivered[0]
                    ]
                    if not pending:
                        raise BlockingIOError
                    number, key = pending[0]
                    last_delivered[0] = number
                    return json.dumps(
                        [key, now[0] + 0.3, number + 1, speed, bool(key)]
                    ).encode()

            wake = Mock()

            def wait(deadline):
                next_input = next((at for at, _ in events if at > now[0] + 1e-9), 0.07)
                now[0] = min(next_input, deadline)

            wake.wait.side_effect = wait
            with patch.object(worker.time, "monotonic", lambda: now[0]):
                mapping = SourcceyClient(
                    SourcceyClientConfig(
                        id="sourccey", remote_ip="127.0.0.1", cameras={}
                    )
                )
                mapping.speed_index = speed
                for at in ticks:
                    now[0] = at
                    key = next(
                        key for stamp, key in reversed(events) if stamp <= at + 1e-9
                    )
                    action = mapping._from_keyboard_to_base_action(list(key))
                    if key:
                        expected.append(
                            (
                                at,
                                {k: v for k, v in action.items() if k.endswith(".vel")},
                            )
                        )
            now[0] = 0.0
            with (
                patch.object(worker.time, "monotonic", lambda: now[0]),
                patch.object(worker, "HostWake", return_value=wake),
                self.assertRaises(EndOfFrames),
            ):
                worker.local(robot, Mock(), channel=Input())
            self.assertEqual(len(actual), len(expected))
            for (at, action), (stamp, reference) in zip(actual, expected):
                self.assertAlmostEqual(at, stamp)
                for axis, value in reference.items():
                    self.assertAlmostEqual(action[axis], value)
            self.assertEqual(stops, [0.020, 0.050])

    def test_expiry_during_a_device_write_does_not_wait_for_next_periodic_tick(self):
        now = [0.0]
        delivered = [False]
        deadlines, stops = [], []

        class Input:
            def setblocking(self, _):
                pass

            def recv(self, _):
                if delivered[0]:
                    raise BlockingIOError
                delivered[0] = True
                return json.dumps(["w", 0.005, 1, 0, True]).encode()

        robot, wake = Mock(), Mock()
        robot.control_capabilities.return_value = {"base_ready": True}

        def write(_):
            now[0] = 0.010
            return True

        robot.send_action.side_effect = write
        robot.stop_motion.side_effect = lambda: stops.append(now[0])

        def wait(deadline):
            deadlines.append(deadline)
            if len(deadlines) == 2:
                raise EndOfFrames
            now[0] = max(now[0], deadline)

        wake.wait.side_effect = wait
        with (
            patch.object(worker.time, "monotonic", lambda: now[0]),
            patch.object(worker, "HostWake", return_value=wake),
            self.assertRaises(EndOfFrames),
        ):
            worker.local(robot, Mock(), channel=Input())
        self.assertEqual(deadlines[0], 0.005)
        self.assertEqual(stops, [0.010])


if __name__ == "__main__":
    unittest.main()
