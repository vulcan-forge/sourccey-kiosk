# Native Sourccey host

This branch adds a Linux ARM64 service inside the kiosk repository. The existing
touchscreen still talks to the private control socket. Studio uses its existing
Sourccey adapter. No extra MCP server runs on the robot.

**This is a bench trial.** The installation below disables actuation for the
entire trial. Hardware behavior, end-to-end timings, stop latency, GPIO polarity,
calibration and failure recovery still need measurements on a Pi 5. The
ordinary kiosk setup and signed releases still use the previous host.

## Try the prebuilt package

Use an already provisioned 64-bit Pi 5 running the current kiosk service with a
saved robot ID, a functioning systemd unit, hardware aliases and libzmq5. Check
the original kiosk is idle or observing with actions off. Keep drive power
isolated for the first trial. The installer refuses active sessions. There is
no need to flash the Pi, install Rust or fetch model packages.

Copy the trusted archive to the Pi. Extract and run from a new directory.

```sh
mkdir sourccey-trial
tar -xzf sourccey-native-arm64.tar.gz -C sourccey-trial
cd sourccey-trial
sha256sum -c SHA256SUMS
sudo python3 native_trial.py trial
sudo python3 native_trial.py status
```

To use **Studio discovery and live video** instead of kiosk-only mode, use
`sudo python3 native_trial.py trial --studio-lan` for the trial command.
The native LAN transport inherits the existing trusted-network model. Any peer
on that network can read camera images and telemetry. Use an isolated robot LAN.
The trial does not permit LAN movement or use the hosted relay.

The installer runs an unprivileged codec and ZeroMQ self-test before switching.
A temporary systemd override replaces the single host process. The installer
checks for a fresh native response with actions disabled, and removes the
override and restarts the previous service if the startup check fails.
Service readiness does not imply working hardware. Inspect sensor status
and compare the actual image from each camera in Studio. Avoid pairing,
commissioning, software updates and maintenance during this trial.

```sh
journalctl -u sourccey-host -b -n 80 --no-pager
sudo python3 native_trial.py rollback
```

The override also disappears on reboot. The original Python environment,
device pairing and calibration files are retained. The installer uses the
system Python for preflight and rollback. The standalone control service has
no Python or LeRobot dependency.

## Integration

- `control/` owns the active hardware session. The standalone supervisor runs
  the kiosk protocol on `/run/sourccey-host/control`. The private audio socket
  serves local ALSA checks. The independent service holds the same
  `/run/sourccey-motion.lock` as the previous host.
- `drivers/` implements Feetech serial I/O, lgpio wheel PWM and lift control,
  MCP3008 feedback, five V4L2 MJPEG capture slots, BQ34Z100 battery readings,
  LSM6DSOX and LIS3MDL sensing, LD19 scans and local audio diagnostics.
  Cameras require 320 × 240 MJPEG. Other camera and IMU variants need separate
  validation. The optional lift and PWM driver needs liblgpio.
- `calibration/` imports the existing arm and lift files under
  `HF_LEROBOT_CALIBRATION/robots` or the standard LeRobot cache. Automatic
  calibration, torque service, battery commissioning and factory QA still
  use the original maintenance environment.
- `safety/` validates ranges and tracks independent monotonic leases for each
  arm, base and lift. Touchscreen drive is exclusive. Commands require fresh
  deadlines and expire within 500 ms. Explicit stop disarms actions. Arm
  position holds and torque release have different physical effects.
- `networking/` implements UDP discovery on 42111, Studio protocol 3 on
  ZeroMQ 5555/5556, and an optional paired Vulcan App relay. The relay checks
  the saved host, robot and session. It rejects unsupported remote events.
  LAN identity is an IP address, not individual authentication. Never expose
  these ports on a public network.
- `telemetry/` holds the latest samples, with freshness and errors. The host
  skips camera serialization without writable consumers. A bounded channel
  keeps capture, status file writes, TLS and JSON encoding off the motor path.
  The PWM refresh target is 50 Hz. Observation scheduling targets ~15 Hz
  while disarmed and ~30 Hz when armed. These are scheduling targets only.

### Studio and data compatibility

Use Studio's standard discovery and connection flow. Agents go through
Studio's authorized robot tools. Hardware grants remain local. The native
host uses the current Studio protocol 3 positive-up shoulders, normalized
joints, and grippers from 0 to 100. Protocol 2 commands are rejected.
Run `sourccey-host --schema` to inspect the ordered 16 state keys and 18
action keys, including the two torque flags. Missing groups stay absent.
Base velocities report commands, not measured odometry. Studio needs at
least one complete reported state group or a healthy camera. A discovered
host with no usable observations cannot be controlled.

No datasets, training, replay or models run on the Pi. The desktop owns
LeRobot dataset conversion and persistence. The tests check the actual
Studio decoder, command encoder and sockets. They do not certify exported
LeRobot datasets or a future connector revision.

### Development and commissioning

Normal provisioning keeps the pinned host. For development with the
existing Python manager, install this branch's manager and audio adapter
alongside its original helpers and the binary at
`/opt/sourccey-host/sourccey-host`. The optional manager switch
`SOURCCEY_NATIVE_HOST=1` delegates observation and drive sessions to the
binary while retaining its hardware lock, Unix datagram controls and
maintenance handoff. Keep the manager's discovery on an isolated LAN.
Standalone mode and supervised mode are mutually exclusive.

The standalone trial explicitly clears the GPIO chip, LAN motion and relay
settings. Before considering motion, independently verify RP1 chip identity,
motor wiring, wheel and lift direction, calibrated joint limits and emergency
stop behavior on a secured fixture with an independent cutoff. Inspect control
loss under disconnection, stuck devices and CPU load. Compare the reported
joint values with the pinned runtime, one hardware owner at a time.
The development driver limits a joint step to 3 normalized units and a lift
step to 8. Large absolute trajectories are not supported. The native host is
not a replacement for a physical emergency stop.

Standalone pairing prompts, full calibration and factory QA, mixer controls,
remote audio and some cloud manual operations remain incomplete. The hosted
relay is opt-in, needs a previously paired profile and has only been tested
over loopback. Keep the original host for normal operation.

## Build and verify

Run in this directory on a development machine. For the release artifact
build on ARM64 Linux with libzmq5 installed or cross-compile for
`aarch64-unknown-linux-gnu`.

```sh
cargo fmt --check
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo test --locked --all-features
python3 -m unittest discover -s tests
cargo build --release --locked --features relay
target/release/sourccey-host --self-test
python3 package.py target/release/sourccey-host sourccey-native-arm64.tar.gz
cargo test --locked --release --lib codec_benchmark -- --ignored --nocapture
```

Set `STUDIO_BRIDGE` to the absolute Studio `scripts/robot_bridge` directory
and `STUDIO_PYTHON` to its interpreter with pyzmq and protobuf. The Windows
fixture also needs `VULCAN_TEST_ZMQ` pointing to a trusted libzmq DLL.
Run `cargo test --locked --all-features studio_ -- --include-ignored`.
The opt-in manual ARM64 workflow exercises the native service without hardware.
In the workstation's LeRobot environment, run
`python tests/check_lerobot.py target/release/sourccey-host` using a binary
built for the workstation to compare feature order with the installed plugin.

For release evaluation, compare cold boot to first valid sensor reading,
first JPEG and usable controls against the same Pi image. Record median,
p95 and worst-case command-to-feedback and stop times with five cameras
active and with a slow viewer. Codec microbenchmarks exclude transport,
scheduling, USB and mechanical delay.
