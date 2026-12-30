"""Dev-only interoperability test. Run via cargo test studio_roundtrip -- --ignored."""

import ast
import json
import math
from pathlib import Path
import sys

sys.path.insert(0, str(Path("robot-protocol").resolve()))
import sourccey_pb2
from robot_control import MotionControls, PROTOCOL_VERSION

# Load only the real parser and its byte budget. Importing worker.py would start
# its stdin command loop and create a ZeroMQ context.
tree = ast.parse(Path("worker.py").read_text(encoding="utf-8"))
tree.body = [
    node for node in tree.body
    if (isinstance(node, ast.FunctionDef) and node.name == "parse_observation")
    or (isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name)
        and node.targets[0].id == "MAX_CAMERA_BYTES")
]
exec(compile(tree, "worker.py", "exec"))
source = sys.stdin.buffer
columns = json.loads(source.readline())
for size in (4, 127, 128, 16383, 16384, 100000):
    length = int.from_bytes(source.read(4), "little")
    version, obs, frames = parse_observation(source.read(length))
    assert version == 3 and obs["interleavedVideo"]
    assert obs["state"] == {name: float(i) for i, name in enumerate(columns)}
    assert len(frames["front_left"]) == size
    assert len(obs["telemetry"]["padding"]) == size


class Collector:
    def send(self, data, _flags):
        print(data.hex())


session = {
    "observation": {"telemetry": {"host_time_ms": 1000, "capabilities": {"joint_feedback": True}}},
    "last_packet": 1, "commands": Collector(),
}
motion = MotionControls(sourccey_pb2, lambda: 1)
for patch in [
    {"left_shoulder_lift.pos": -3.5, "untorque_left": False},
    {"right_gripper.pos": 0.0, "untorque_right": False},
    {"x.vel": 0.0, "y.vel": 0.5, "theta.vel": 0.0},
    {"z.pos": 50.0}, {"stop_motion": True},
]:
    motion._send(session, patch)
