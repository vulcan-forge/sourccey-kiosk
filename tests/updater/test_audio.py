"""The kiosk forwards settings to the shared owner without enabling actions."""

import sys
import threading
import unittest
from pathlib import Path
from unittest.mock import Mock

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/robot"))
from audio import AudioSettings


class AudioSettingsTests(unittest.TestCase):
    def setUp(self):
        self.supervisor = Mock()
        self.supervisor.guard = threading.RLock()
        self.supervisor.status.return_value = {
            "mode": "observe",
            "sample": {
                "events": {
                    "enabled": True,
                    "session_id": "active",
                    "robot_id": "robot",
                    "profile_id": "default",
                }
            },
        }
        self.client = Mock()
        self.client.request.return_value = {
            "status": "completed",
            "audio_state": {
                "microphone_enabled": True,
                "playback_enabled": False,
                "volume_percent": 74,
            },
        }
        self.factory = Mock(return_value=self.client)
        self.adapter = AudioSettings(self.supervisor, self.factory)

    def test_actions_off_status_does_not_start_a_host_or_change_switches(self):
        result = self.adapter.handle({"op": "audioStatus"})
        self.assertEqual(result["session_id"], "active")
        event = self.client.request.call_args.args[0]
        self.assertEqual(event["command"], {"operation": "audio_status"})
        self.assertEqual(event["schema_version"], 4)
        self.supervisor.start.assert_not_called()
        self.supervisor.handle.assert_not_called()
        self.client.close.assert_called_once()

    def test_audio_tests_are_session_bound_and_return_no_samples(self):
        request = dict(op="audioTest", direction="microphone", session_id="active")
        with self.assertRaises(ValueError):
            self.adapter.handle(dict(request, session_id="old"))
        self.client.request.return_value = dict(status="completed", level_dbfs=-24)
        self.assertEqual(self.adapter.handle(request), {"level": -24})
        cmd = self.client.request.call_args.args[0]["command"]
        self.assertEqual(cmd["replay_device_id"], "speaker")
        self.assertEqual(cmd["duration_ms"], 3000)
        self.assertEqual(
            self.adapter.handle(dict(request, direction="playback")), {"played": True}
        )
        self.assertEqual(
            self.client.request.call_args.args[0]["command"]["operation"],
            "test_speaker",
        )
        self.client.request.return_value = dict(status="rejected", detail="disabled")
        with self.assertRaisesRegex(ValueError, "disabled"):
            self.adapter.handle(request)

    def test_atomic_switch_changes_only_the_requested_direction(self):
        self.adapter.handle(
            {
                "op": "audioDirection",
                "session_id": "active",
                "direction": "microphone",
                "enabled": False,
            }
        )
        command = self.client.request.call_args.args[0]["command"]
        self.assertEqual(
            command,
            {
                "operation": "set_audio_direction",
                "direction": "microphone",
                "enabled": False,
            },
        )
        self.assertNotIn("playback", command)

    def test_volume_returns_actual_readback(self):
        result = self.adapter.handle(
            {"op": "audioVolume", "session_id": "active", "volume_percent": 75}
        )
        self.assertEqual(result["volume_percent"], 74)
        self.assertEqual(
            self.client.request.call_args.args[0]["command"]["volume_percent"], 75
        )

    def test_old_session_and_invalid_input_never_reach_event_service(self):
        for request in (
            {
                "op": "audioDirection",
                "session_id": "retired",
                "direction": "microphone",
                "enabled": True,
            },
            {
                "op": "audioDirection",
                "session_id": "active",
                "direction": "microphone",
                "enabled": 1,
            },
            {"op": "audioVolume", "session_id": "active", "volume_percent": True},
            {"op": "audioVolume", "session_id": "active", "volume_percent": 101},
            {"op": "record_microphone"},
        ):
            with self.subTest(request=request), self.assertRaises(ValueError):
                self.adapter.handle(request)
        self.factory.assert_not_called()

    def test_stopped_service_and_failed_requests_are_not_reported_as_success(self):
        self.supervisor.status.return_value = {"mode": "idle"}
        with self.assertRaisesRegex(ValueError, "unavailable"):
            self.adapter.handle({"op": "audioStatus"})
        self.factory.assert_not_called()
        self.setUp()
        self.client.request.return_value = {
            "status": "failed",
            "detail": "Mixer readback failed",
        }
        with self.assertRaisesRegex(ValueError, "Mixer readback failed"):
            self.adapter.handle({"op": "audioStatus"})
        self.client.close.assert_called_once()

    def test_audio_wait_does_not_hold_supervisor_lock(self):
        acquired = []

        def request(_):
            def check():
                success = self.supervisor.guard.acquire(timeout=0.2)
                acquired.append(success)
                if success:
                    self.supervisor.guard.release()

            thread = threading.Thread(target=check)
            thread.start()
            thread.join()
            return {
                "status": "completed",
                "audio_state": {"microphone_enabled": False, "playback_enabled": False},
            }

        self.client.request.side_effect = request
        self.adapter.handle({"op": "audioStatus"})
        self.assertEqual(acquired, [True])
