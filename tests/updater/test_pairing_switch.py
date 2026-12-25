import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/robot"))
import station


class PairingSwitch(unittest.TestCase):
    def test_new_server_never_receives_previous_token(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(
            station, "SETTINGS", Path(tmp)
        ), patch.object(station, "CACHE", Path(tmp)), patch.object(
            station, "request"
        ) as request:
            old = {"relay_http_base_url": "http://192.168.1.2:8791",
                   "device_auth_token": "previous"}
            api = "http://192.168.1.3:3000"
            station.save(station.SETTINGS / "environment.json", "local")
            path = station.credentials()
            station.save(path, old)
            station.handle({"op": "environment", "name": "local",
                            "api": api, "portal": "http://localhost:3001"})
            for op in ("pairStatus", "pair"):
                self.assertIsNone(station.handle({"op": op})["status"])
            request.assert_not_called()
            start = {"code": "AABBCCDDEEFF", "proof": "b" * 64, "expiresIn": 300}
            request.return_value = start
            code = station.robot_code("start", "", "")["code"]
            self.assertEqual(request.call_args.args[0], api + "/api/v1/bridge/code")
            self.assertEqual(len(request.call_args.args), 2)
            station.robot_code("cancel", code, "")
            self.assertEqual(station.read(path, {}), old)
            station.robot_code("start", "", "")
            request.return_value = {"protocol": "vulcan-robot/v1", "bridgeId": "new",
                                    "robotId": "new:wrong", "token": "replacement"}
            with self.assertRaises(ValueError):
                station.robot_code("confirm", code, "123ABC")
            self.assertEqual(station.read(path, {}), old)
            request.return_value["robotId"] = "new:" + station.device_id()
            result = station.robot_code("confirm", code, "123ABC")
            self.assertEqual(result["status"], "claimed")
            self.assertEqual(station.read(path, {})["relay_http_base_url"], api)
            self.assertNotIn("previous", str(request.call_args_list))
            self.assertNotIn("replacement", str(result))
