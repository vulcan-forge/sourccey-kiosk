import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import Mock, call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy"))
import provision


class Activation(unittest.TestCase):
    def test_host_then_display_from_ssh_with_greeter(self):
        progress = Mock()
        with patch.object(provision, "run") as run:
            run.side_effect = [
                None,
                Mock(stdout="1 user\nc2 lightdm\n"),
                Mock(stdout="Class=user\nService=sshd\nType=unspecified"),
                Mock(stdout="Class=greeter\nType=x11"),
                None,
            ]
            provision.activate(progress, True)
        self.assertEqual(
            [c for c in run.call_args_list if c.args[0][0] == "systemctl"],
            [
                call(["systemctl", "start", "sourccey-host.service"]),
                call(["systemctl", "restart", "lightdm.service"]),
            ],
        )
        self.assertFalse(progress.set.call_args.kwargs["restart_required"])

    def test_ui_only_starts_display_without_host(self):
        with patch.object(provision, "run", return_value=Mock(stdout="")) as run:
            provision.activate(Mock(), False)
        self.assertEqual(run.call_count, 2)
        self.assertEqual(run.call_args, call(["systemctl", "restart", "lightdm.service"]))

    def test_preserves_desktop_or_unknown_session(self):
        for details in (
            Mock(stdout="Class=user\nType=wayland"),
            Mock(stdout="Class=user\nType=x11"),
            subprocess.CalledProcessError(1, "loginctl"),
        ):
            with self.subTest(details=details), patch.object(provision, "run") as run:
                progress = Mock()
                run.side_effect = [Mock(stdout="2 user"), details]
                provision.activate(progress, False)
                self.assertTrue(progress.set.call_args.kwargs["restart_required"])
                self.assertTrue(all(c.args[0][0] == "loginctl" for c in run.call_args_list))
