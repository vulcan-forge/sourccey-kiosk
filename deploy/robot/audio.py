"""Local settings adapter to the existing 5557 event owner. Never opens devices."""

import json
import socket
import socketserver
import threading
import time
import uuid


class AudioSettings:
    def __init__(self, supervisor, client_factory=None):
        self.supervisor = supervisor
        self.client_factory = client_factory

    def handle(self, request):
        # Only take the supervisor lock to inspect state. Network waits must not
        # delay drive, disarm or status requests on the main control socket.
        with self.supervisor.guard:
            state = self.supervisor.status()
        identity = state.get("sample", {}).get("events", {})
        if (
            state.get("stopping")
            or state.get("mode") not in ("observe", "remote", "disarming")
            or not identity.get("enabled")
        ):
            raise ValueError(
                "Audio service unavailable. The observation host must be running."
            )
        if identity.get("native") is True:
            # Fixed local endpoint. Rust independently checks consent, current
            # session and allowed operations, including on standalone kiosks.
            try:
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                    client.settimeout(10)
                    client.connect("/run/sourccey-host/native-audio")
                    client.sendall(json.dumps(request).encode() + b"\n")
                    with client.makefile("rb") as stream:
                        response = json.loads(stream.readline(8192))
            except (OSError, ValueError) as exc:
                raise ValueError("Native audio unavailable") from exc
            if "data" not in response:
                raise ValueError(response.get("error", "Audio request failed"))
            return response["data"]
        operation = request.get("op")
        command = {"operation": "audio_status"}
        if operation in ("audioDirection", "audioVolume", "audioTest"):
            if request.get("session_id") != identity.get("session_id"):
                raise ValueError(
                    "Audio session changed. Refresh settings and try again."
                )
            if operation == "audioTest":
                if request.get("direction") == "microphone":
                    command = dict(
                        operation="record_microphone",
                        device_id="microphone",
                        duration_ms=3000,
                        max_duration_ms=8500,
                        replay_device_id="speaker",
                    )
                elif request.get("direction") == "playback":
                    command = dict(
                        operation="test_speaker",
                        device_id="speaker",
                        max_duration_ms=3000,
                    )
                else:
                    raise ValueError("Invalid test direction")
            elif operation == "audioDirection":
                if (
                    request.get("direction") not in ("microphone", "playback")
                    or type(request.get("enabled")) is not bool
                ):
                    raise ValueError("Invalid audio switch")
                command = dict(
                    operation="set_audio_direction",
                    direction=request["direction"],
                    enabled=request["enabled"],
                )
            else:
                if (
                    type(request.get("volume_percent")) is not int
                    or not 0 <= request["volume_percent"] <= 100
                ):
                    raise ValueError("Invalid speaker volume")
                command = dict(
                    operation="set_speaker_volume",
                    device_id="speaker",
                    volume_percent=request["volume_percent"],
                )
        elif operation != "audioStatus":
            raise ValueError("Unsupported audio setting")
        event = dict(
            schema_version=4,
            kind="audio_event",
            request_id=uuid.uuid4().hex,
            ttl_ms=600 if operation == "audioTest" else 2000,
            command=command,
            **{key: identity[key] for key in ("session_id", "robot_id", "profile_id")},
        )
        if self.client_factory:
            client = self.client_factory()
        else:
            client = Client()
        try:
            result = client.request(event)
        finally:
            client.close()
        if result.get("status") == "rejected" and "schema version" in result.get(
            "detail", ""
        ):
            raise ValueError(
                "Robot runtime update required for Audio settings (0.2.18 or newer)."
            )
        if result.get("status") != "completed":
            raise ValueError(result.get("detail", "Audio request failed"))
        if operation == "audioTest":
            if request["direction"] == "microphone":
                level = result.get("level_dbfs")
                if type(level) is not int or not -100 <= level <= 0:
                    raise ValueError("Microphone level unavailable")
                return {"level": level}
            return {"played": True}
        audio = result.get("audio_state")
        if (
            not isinstance(audio, dict)
            or type(audio.get("microphone_enabled")) is not bool
            or type(audio.get("playback_enabled")) is not bool
        ):
            raise ValueError("Runtime update required for audio settings")
        return dict(audio, session_id=identity["session_id"])


class Client:
    def __init__(self):
        import zmq

        self.zmq = zmq
        self.context = zmq.Context()
        self.socket = self.context.socket(zmq.DEALER)
        for option, value in (
            (zmq.LINGER, 0),
            (zmq.IMMEDIATE, 1),
            (zmq.SNDHWM, 4),
            (zmq.RCVHWM, 8),
            (zmq.MAXMSGSIZE, 16384),
        ):
            self.socket.setsockopt(option, value)
        self.socket.connect("tcp://127.0.0.1:5557")

    def request(self, event):
        testing = event["command"]["operation"] in ("test_speaker", "record_microphone")
        deadline, next_send = time.monotonic() + (10 if testing else 2.5), 0
        while time.monotonic() < deadline:
            if time.monotonic() >= next_send:
                try:
                    self.socket.send_json(event, flags=self.zmq.NOBLOCK)
                except self.zmq.Again:
                    pass
                next_send = time.monotonic() + 0.2
            if self.socket.poll(50, self.zmq.POLLIN):
                result = self.socket.recv_json()
                if (
                    result.get("request_id") != event["request_id"]
                    or result.get("session_id") != event["session_id"]
                ):
                    continue
                if result.get("status") not in ("queued", "playing", "recording"):
                    return result
        raise ValueError(
            "Audio service did not confirm the request. Refresh to read actual state."
        )

    def close(self):
        self.socket.close(0)
        self.context.term()


def serve(supervisor, path):
    adapter = AudioSettings(supervisor)
    slots = threading.BoundedSemaphore(4)

    class Handler(socketserver.StreamRequestHandler):
        def handle(self):
            self.connection.settimeout(3)
            if not slots.acquire(blocking=False):
                self.wfile.write(b'{"error":"Audio settings busy"}\n')
                return
            try:
                try:
                    data = json.loads(self.rfile.readline(4096))
                    reply = {"data": adapter.handle(data)}
                except ValueError as exc:
                    reply = {"error": str(exc)}
                except Exception:
                    reply = {"error": "Audio service unavailable. Check service logs."}
                self.wfile.write(json.dumps(reply, allow_nan=False).encode() + b"\n")
            finally:
                slots.release()

    class Server(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
        daemon_threads = True

    path.unlink(missing_ok=True)
    with Server(str(path), Handler) as server:
        server.serve_forever(poll_interval=0.2)
