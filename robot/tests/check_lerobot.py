"""Opt-in desktop comparison against the installed Sourccey LeRobot plugin."""
import json
import subprocess
import sys

from lerobot_robot_sourccey.robots.sourccey.sourccey_client import SourcceyClient


def check(binary):
    # Read pure feature descriptors without invoking __init__ or opening devices.
    client = object.__new__(SourcceyClient)
    schema = json.loads(subprocess.check_output([binary, "--schema"]))
    if list(client._state_order) != schema["observation.state"]:
        raise ValueError("LeRobot state field order differs")
    if list(client.action_features) != schema["action"]:
        raise ValueError("LeRobot action field order differs")
    print("Matched LeRobot state and action feature names in order.")


if __name__ == "__main__":
    check(sys.argv[1])
