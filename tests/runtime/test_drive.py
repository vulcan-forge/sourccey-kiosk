"""Drive-loop integration checks; run with the pinned robot environment on PYTHONPATH."""

import json
import sys
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/robot"))
import worker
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
            for frame, key in enumerate(keys):
                reference_clock.frame = frame
                action = mapping._from_keyboard_to_base_action(
                    [key] if key else [], None
                )
                if key:
                    expected.append(
                        (frame, {k: v for k, v in action.items() if k.endswith(".vel")})
                    )

        clock = Clock()
        actual, stops = [], []
        robot = Mock()
        robot.control_capabilities.return_value = {
            "base_ready": True,
            "lift_ready": True,
        }
        robot.send_action.side_effect = lambda command: (
            actual.append((clock.frame, command)) or True
        )
        robot.stop_motion.side_effect = lambda: stops.append(clock.frame)
        with (
            patch.dict("os.environ", {"KIOSK_FD": "7"}),
            patch.object(
                worker.socket, "socket", return_value=Channel(clock, keys, speed)
            ),
            patch.object(worker.time, "monotonic", clock.now),
            patch.object(worker.time, "sleep", clock.sleep),
            patch.object(worker, "publish"),
            self.assertRaises(EndOfFrames),
        ):
            worker.local(robot, Mock())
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

    def test_quick_release_and_reverse_keeps_slew(self):
        for forward, reverse, axis in [("w", "s", "x.vel"), ("a", "d", "y.vel")]:
            actual, stops = self.run_frames([forward, "", reverse], 1)
            self.assertEqual(stops, [1])
            self.assertGreater(actual[0][1][axis] * actual[1][1][axis], 0)


if __name__ == "__main__":
    unittest.main()
