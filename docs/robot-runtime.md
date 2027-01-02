# Sourccey service

The systemd unit launches `/opt/sourccey-host/sourccey-host --standalone` as
the kiosk login. Rust owns sensors, drive, maintenance, control leases and
Studio protocol 3. The GTK4 application sends commands and reads calibration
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

## Dim-room camera capture

For a controlled indoor setup, set `SOURCCEY_CAMERA_PROFILE=dim-30` in
`native.env` before the next idle host start. Leave it unset for normal
automatic exposure. This profile is specific to Innomaker-U20CAM-720P cameras
negotiating 30 FPS with gain already at zero. It leaves gain untouched,
uses manual 33 ms exposure and gamma 140, and disables dynamic frame rate.
It can overexpose brighter rooms and blur moving objects. Check a representative
scene before recording. The host restores prior settings on normal stream
close or failed setup. Remove the setting and restart the idle host to revert.

Check `dim_30_active` and `capture_fps` in each camera's observation telemetry.
Capture rate is independent of preview delivery and dataset recording rates.

## Adaptive capture and native recording

Set `SOURCCEY_CAMERA_PROFILE=adaptive-30` instead of `dim-30` for adaptive
MJPEG on the same supported devices. Each camera starts at 33 ms and
gamma 140. While streaming, its worker checks a reduced luminance image
every 750 ms. After two matching readings it can shorten exposure, restore
it up to 33 ms, or adjust gamma from 100 to 150 on front cameras or 190 on
wrists. Gain stays untouched. Raw video skips metering. Verify image quality
in the intended workspace before collecting training data.

A native viewer can request the `preview dataset` lease after seeing
`datasetV1`. It receives original camera JPEGs stamped on one host clock
until it changes the subscription, disconnects or loses its observation
lease. The viewer must handle gaps when source or network capacity is low.
When the header advertises `datasetPacing`, the viewer can request
`preview dataset15` or `preview dataset10` under congestion. These skip
frames independently per feed with 60 or 92 ms minimum spacing to tolerate
jitter at 30 FPS. Renew with `preview dataset` for unrestricted delivery.
Recording does not modify the installed camera profile or command rate.

LAN telemetry carries `motor_snapshot_ms` on the same process-local
monotonic clock as camera captures. This marks the control state snapshot,
which may contain earlier hardware readings. Discard history on reconnect.

## Studio connector

The Rust service sends the discovery ID, a fresh boot UUID and a fixed
physical mapping revision in its connector v1 profile. Change the revision
in the SDK's `crates/vulcan-connector/src/connector.rs` with any physical
remapping. Both shoulder and mirrored gripper directions follow Studio
protocol 3, including older calibration imports. Studio and the host share
wire constants from `vulcan-core`. Run the SDK interop tests before updating
the host's pinned revision.

With LAN control explicitly enabled, Robot shows the installed parts above
the drive pad. All are selected initially. Deselect any parts to keep local,
then tap Control Robot. A session with no parts selected is observation-only
for Studio. Stop before changing access. Power-up, reconnection and viewing
the page do not start a session. Local drive uses its own socket. A selected part still
requires healthy feedback, local authorization and an available lease.
The native LAN receiver checks the full binding and rejects duplicate
command IDs, unknown fields, expired packets and mixed requests containing a
denied part. A valid stop remains independent of grants. This protocol does
not authenticate LAN peers. Keep the network isolated.

Use `STUDIO_BRIDGE` and `STUDIO_PYTHON` as in [the native test instructions](../robot/README.md).
The real socket test runs the Studio profile negotiator and command encoder
with the Rust telemetry encoder and bound packet receiver. The codec test
also covers telemetry-only startup before the cameras are ready.

### Reproduce the connection measurement

With the bridge test environment configured, run the following in `robot/`.

```sh
cargo test --locked --test lan studio_first_observation_benchmark -- --ignored --nocapture
```

This uses a warm Python process, 50 fresh loopback connections per path,
a small marker packet and staggered connection times. On the Windows
development machine, the 66 ms timer measured 35.970 ms median and 64.389 ms
p95. Waiting on socket writability measured 0.819 ms median and 0.983 ms p95.
This isolates the wait for the first packet. It excludes discovery, camera
capture, UI rendering, actual robot control and the Pi network. The active
motor loop never waits for the observation socket.

## Wheel direction and action changes

Studio and the touchscreen send positive body X for Forward. The host passes
the Sourccey installation's longitudinal inversion to the SDK when opening
the physical base. QA uses the same constructor and body frame. For pure
Forward, the expected front-left, front-right, rear-left and rear-right signs
are minus, plus, minus, plus. Backward reverses all four signs. Lateral and
yaw commands keep their original signs. Reported velocity is the requested
body velocity. There is no wheel encoder confirmation.

The touchscreen reads the supervisor's cached status at 35 ms intervals
during the first 800 ms of a requested change, then at 120 ms intervals
until confirmation or timeout. Idle views retain the 500 ms interval.
The host continues to accept Stop independently of movement permissions.
