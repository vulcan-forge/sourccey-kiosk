# Sourccey service

The systemd unit launches `/opt/sourccey-host/sourccey-host --standalone` as
the kiosk login. Rust owns sensors, drive, maintenance, control leases and
Studio protocol 3. The Tauri application sends commands and reads calibration
through the private Unix socket. No robot Python interpreter starts with
the host. Provisioning, software updates, OS settings, pairing and optional
terminal tools still use system Python.

## Migration

1. Back up the test image, robot identity, calibration and pairing files.
   Stop drive, previous hosts and autostart tasks. Check
   `python3 setup/setup.py --preflight`. Use a dedicated, isolated robot LAN.
2. For a temporary observation trial use [the prebuilt host](../robot/README.md).
   For a full test use [the development build](pi-install.md#development-build-on-a-test-pi).
   Updating only the UI cannot migrate an old robot service.
3. Provisioning runs `migrate_profile.py` under the kiosk account. It keeps the
   device UUID, copies only missing arm, lift and per-environment pairing JSON
   from the previous cache and leaves the originals intact. Native storage is
   `~/.local/share/sourccey`. Keep this private. No datasets live here.
4. Inspect `systemctl status sourccey-host`, `robot-control status` and
   `python3 deploy/doctor.py`. Check the native host version, robot ID,
   disabled actions and live samples. Compare joint values with your backup.
   A malformed combined calibration disables its use, even if older per-arm
   files still exist. Restore a verified backup while the service is stopped.
5. Follow [the calibration and QA procedure](../robot/README.md#full-branch-install-and-factory-qa).
   The operator must confirm actual wheel motion and audio quality.
   A failed QA section stops the motion sequence. Calibration commits before
   the joint, lift and wheel checks.

## Vulcan App connection

Pair in the appropriate kiosk environment. Credentials are stored separately
under `pairing/{local,staging,production}/vulcan_app_credentials.json` inside
the native storage directory. Switching environments requires checking the
active identity and restarting the idle service. The hosted relay is opt-in
with `SOURCCEY_NATIVE_RELAY=1` and `VULCAN_DEVICE_CREDENTIALS_PATH` set to the absolute path of the matching private credentials file. Validate on a test account first. Do not
enable remote control for the first bench test.

The installed service accepts settings from `/etc/sourccey-kiosk/native.env`.
LAN observation is on by default and allows peers on that network to see
camera feeds. Use `SOURCCEY_NATIVE_LAN=0` for kiosk-only operation. LAN
motion requires the separate `SOURCCEY_NATIVE_LAN_CONTROL=1` switch and local
authorization. Keep it off for calibration. Never forward discovery or
command ports to a public network.

The terminal helper calls the same private socket. `robot-control status`
is passive. `robot-control start` requests action acceptance and
`robot-control stop` disarms. Never rely on a software stop alone. Keep
the independent power cutoff accessible throughout any powered test.
