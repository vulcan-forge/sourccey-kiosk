"""Optional real Rust-broker/Python-runtime integration. No robot devices are opened."""

import asyncio
import json
import os
import socket
import subprocess
import tempfile
import time
import unittest
import urllib.request
from pathlib import Path
from unittest.mock import Mock, patch

import websockets

from lerobot_robot_sourccey.robots.protobuf.generated import sourccey_pb2
from lerobot_robot_sourccey.robots.protobuf.sourccey_protobuf import SourcceyProtobuf
from lerobot_robot_sourccey.robots.sourccey.host_control import (
    CommandSession,
    RelayMailbox,
    SessionEnded,
)
from lerobot_robot_sourccey.robots.sourccey.modules.events.runtime import AudioPolicy
from lerobot_robot_sourccey.robots.sourccey.modules.events.transport import EventChannel
from lerobot_robot_sourccey.robots.sourccey.modules.websocket_relay.bridge import (
    WebsocketRelayBridge,
)
from lerobot_robot_sourccey.robots.sourccey.modules.websocket_relay.config import (
    WebsocketRelayConfig,
    NoActiveRobotSessionError,
)


@unittest.skipUnless(
    os.environ.get("VULCAN_TEST_BACKEND"),
    "Set VULCAN_TEST_BACKEND to the built Vulcan backend binary",
)
class VulcanContract(unittest.IsolatedAsyncioTestCase):
    async def test_three_channels_interoperate_with_the_actual_vulcan_backend(self):
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]
        base = f"http://127.0.0.1:{port}"
        process = subprocess.Popen(
            [os.environ["VULCAN_TEST_BACKEND"]],
            env=dict(
                os.environ,
                VULCAN_PORT=str(port),
                VULCAN_WEB_ORIGIN="http://localhost:3000",
            ),
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )

        def api(path, body=None, token=None):
            request = urllib.request.Request(
                base + path,
                data=json.dumps(body).encode() if body is not None else None,
                headers={
                    "Content-Type": "application/json",
                    **({"Authorization": "Bearer " + token} if token else {}),
                },
            )
            with urllib.request.urlopen(request, timeout=2) as result:
                return json.load(result)

        bridge = None
        tasks = []
        clients = []
        event_channel = None
        try:
            for _ in range(100):
                try:
                    api("/health")
                    break
                except OSError:
                    await asyncio.sleep(0.02)
            owner = api("/registry/workspaces", {})["token"]
            code = api("/registry/pairing", {}, owner)["code"]
            device = api(
                "/api/v1/bridge/pair",
                {
                    "code": code,
                    "name": "Sourccey contract fixture",
                    "kind": "robot",
                    "device_id": "01234567-1234-4123-8123-012345678901",
                },
            )
            control = api(
                "/registry/control",
                {"op": "start", "robot_id": device["robotId"]},
                owner,
            )
            with tempfile.TemporaryDirectory() as folder:
                credentials = Path(folder) / "credentials.json"
                credentials.write_text(
                    json.dumps(
                        {
                            "protocol": "vulcan-robot/v1",
                            "relay_http_base_url": base,
                            "relay_ws_base_url": base.replace("http", "ws"),
                            "device_auth_token": device["token"],
                            "owned_robot_id": device["robotId"],
                        }
                    )
                )
                with patch.dict(
                    os.environ, {"VULCAN_DEVICE_CREDENTIALS_PATH": str(credentials)}
                ):
                    config = WebsocketRelayConfig.from_env()
                self.assertEqual(config.robot_id, device["robotId"])
                self.assertEqual(
                    config.websocket_relay_session_id, control["session_id"]
                )
                for channel in ("actions", "observations", "events"):
                    self.assertNotIn(device["token"], config.channel_url(channel))
                inbox = RelayMailbox()
                robot = Mock()
                robot.protobuf_converter = SourcceyProtobuf()
                applied = []
                robot.send_action.side_effect = lambda action: (
                    applied.append(action) or action
                )
                gate = CommandSession(robot)
                ended = asyncio.Event()
                event_channel = EventChannel(
                    "tcp://127.0.0.1:*", AudioPolicy("internal", "sourccey", "default")
                )
                event_channel.start()
                bridge = WebsocketRelayBridge(
                    config,
                    on_connected=lambda _: inbox.state("connection", True),
                    on_disconnected=lambda: inbox.state("connection", False),
                    on_command=lambda payload: inbox.command("connection", payload),
                    observation_source=inbox.take_observation,
                    event_endpoint=event_channel.endpoint,
                    event_identity={
                        "session_id": "internal",
                        "robot_id": "sourccey",
                        "profile_id": "default",
                    },
                    events_authorized=lambda: inbox.events_authorized("connection"),
                )
                tasks.append(asyncio.create_task(bridge.run_forever()))
                for channel in ("actions", "observations", "events"):
                    url = config.channel_url(channel).replace(
                        "role=robot", "role=browser"
                    )
                    clients.append(
                        await websockets.connect(
                            url,
                            origin="http://localhost:3000",
                            additional_headers={
                                "Cookie": "vulcan_robot_session=" + owner
                            },
                        )
                    )
                actions, observations, events = clients

                actions_enabled = False

                async def hardware_loop():
                    while True:
                        connection, command = inbox.take_command()
                        try:
                            gate.tick(connection)
                            if command:
                                gate.accept(
                                    ("cloud", command[0]),
                                    command[1],
                                    authorized=lambda: inbox.is_current(command[0]),
                                )
                        except SessionEnded:
                            ended.set()
                            return
                        inbox.control(gate.owner, gate.command_deadline)
                        telemetry = {
                            "capabilities": {
                                "base_ready": True,
                                "arms": {
                                    "left": {"ready": True},
                                    "right": {"ready": True},
                                },
                            },
                            "control": {"owner": gate.owner[0] if gate.owner else None, "actions_enabled": actions_enabled},
                            "battery": {"healthy": False},
                        }
                        status = json.dumps(
                            {
                                "type": "robot.status.v1",
                                "host_time_ms": int(time.time() * 1000),
                                "telemetry": telemetry,
                            }
                        ).encode()
                        raw = sourccey_pb2.SourcceyRobotState(
                            protocol_version=2
                        ).SerializeToString()
                        inbox.observation(raw, status)
                        await asyncio.sleep(0.02)

                tasks.append(asyncio.create_task(hardware_loop()))
                keys = []

                async def controller():
                    while True:
                        await actions.send(
                            json.dumps(
                                {
                                    "type": "robot.command.v1",
                                    "session_id": control["session_id"],
                                    "command": {
                                        "manual": {"keys": keys, "speed": 0},
                                        "expires_at_unix_ms": int(time.time() * 1000)
                                        + 250,
                                    },
                                }
                            )
                        )
                        await asyncio.sleep(0.05)

                # Wait for actual metadata before starting motor leases.
                for _ in range(20):
                    message = await asyncio.wait_for(observations.recv(), 2)
                    if (
                        isinstance(message, str)
                        and json.loads(message).get("type") == "robot.status.v1"
                    ):
                        break
                # A viewing session has metadata and binary observations without any motor command.
                self.assertFalse(applied)
                await actions.send(json.dumps({"type": "robot.command.v1", "session_id": control["session_id"], "command": {"manual": {"keys": ["w"], "speed": 0}, "expires_at_unix_ms": int(time.time() * 1000) + 250}}))
                await asyncio.sleep(.05)
                self.assertFalse(applied)
                actions_enabled = True
                await asyncio.sleep(.05)
                self.assertFalse(applied)  # Enabling never replays that earlier command.
                controller_task = asyncio.create_task(controller())
                tasks.append(controller_task)
                for _ in range(50):
                    if gate.owner:
                        break
                    await asyncio.sleep(0.02)
                self.assertEqual(gate.owner, ("cloud", "connection"))
                keys.append("w")
                for _ in range(50):
                    if applied and applied[-1].get("x.vel", 0) > 0:
                        break
                    await asyncio.sleep(0.02)
                self.assertGreater(applied[-1]["x.vel"], 0)
                keys.clear()
                for _ in range(50):
                    if applied[-1].get("x.vel") == 0:
                        break
                    await asyncio.sleep(0.02)
                self.assertEqual(applied[-1]["x.vel"], 0)
                await events.send(
                    json.dumps(
                        {
                            "type": "robot.event.v1",
                            "session_id": control["session_id"],
                            "event": {
                                "request_id": "state",
                                "ttl_ms": 2000,
                                "command": {"operation": "audio_status"},
                            },
                        }
                    )
                )
                for _ in range(20):
                    reply = json.loads(await asyncio.wait_for(events.recv(), 2))
                    if reply.get("type") == "robot.event_result.v1":
                        break
                self.assertEqual(reply["result"]["status"], "completed")
                self.assertEqual(reply["result"]["request_id"], "state")
                await actions.close()
                controller_task.cancel()
                await asyncio.wait_for(ended.wait(), 2)
                robot.stop_motion.assert_called_once()
                self.assertEqual(
                    api("/api/v1/robot/session/active", token=device["token"])[
                        "status"
                    ],
                    "idle",
                )
                with (
                    patch.dict(
                        os.environ, {"VULCAN_DEVICE_CREDENTIALS_PATH": str(credentials)}
                    ),
                    self.assertRaises(NoActiveRobotSessionError),
                ):
                    WebsocketRelayConfig.from_env()
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)
            if bridge:
                await bridge.close()
            for client in clients:
                await client.close()
            if event_channel:
                event_channel.close()
            process.terminate()
            process.wait(timeout=5)
