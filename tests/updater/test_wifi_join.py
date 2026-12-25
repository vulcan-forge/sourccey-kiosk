import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/robot"))
import station


class WifiJoinTests(unittest.TestCase):
    @patch.object(station, "network", return_value={"ip": "192.0.2.1"})
    @patch.object(station.subprocess, "run")
    def test_join_passes_one_private_answer_and_refreshes(self, run, network):
        run.return_value = subprocess.CompletedProcess([], 0, b"", b"")
        password = " Test:$! #é "
        status = station._handle({"op": "join", "name": "Lab 5G", "password": password})
        self.assertEqual(status, network.return_value)
        run.assert_called_once()
        args = run.call_args.args[0]
        options = run.call_args.kwargs
        self.assertEqual(args[-1], "Lab 5G")
        self.assertIn("--ask", args)
        self.assertEqual(args[args.index("--wait") + 1], "60")
        self.assertGreater(options["timeout"], 60)
        self.assertNotIn(password, str(args))
        self.assertEqual(options["input"], (password + "\n").encode())

    @patch.object(station.subprocess, "run")
    def test_open_network_sends_no_password(self, run):
        run.return_value = subprocess.CompletedProcess([], 0, b"", b"")
        station.join_wifi("Guest", "")
        self.assertEqual(run.call_args.kwargs["input"], b"")

    @patch.object(station.subprocess, "run")
    def test_join_errors_do_not_expose_command_output(self, run):
        for code, detail, message in (
            (3, b"", "60 seconds"),
            (4, b"Secrets were required, but not provided", "authentication"),
            (4, b"IP configuration could not be reserved", "IP address"),
            (4, b"Not authorized", "permission"),
            (8, b"", "not running"),
            (10, b"", "not found"),
            (4, b"unknown", "exit 4"),
        ):
            with self.subTest(code=code, detail=detail):
                run.return_value = subprocess.CompletedProcess(
                    [], code, b"private-value", detail + b" private-value"
                )
                with self.assertRaisesRegex(station.WifiJoinError, message) as error:
                    station.join_wifi("Lab", "private-value")
                self.assertNotIn("private-value", str(error.exception))

    @patch.object(station.subprocess, "run")
    def test_stalled_process_and_failed_status_refresh_are_distinct(self, run):
        run.side_effect = subprocess.TimeoutExpired("nmcli", 65)
        with self.assertRaisesRegex(station.WifiJoinError, "60 seconds"):
            station.join_wifi("Lab", "private-value")
        run.side_effect = None
        run.return_value = subprocess.CompletedProcess([], 0, b"", b"")
        with patch.object(station, "network", side_effect=ValueError):
            with self.assertRaisesRegex(station.WifiJoinError, "Wi-Fi connected"):
                station._handle({"op": "join", "name": "Lab"})
