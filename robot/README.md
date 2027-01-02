# Native Sourccey host

This branch adds a Linux ARM64 service inside the kiosk repository. The existing
touchscreen still talks to the private control socket. Studio uses its existing
Sourccey adapter. No extra MCP server runs on the robot.

**This is a bench trial.** The installation below disables actuation for the
entire trial. Hardware behavior, end-to-end timings, stop latency, GPIO polarity,
calibration and failure recovery still need measurements on a Pi 5. The branch packages Rust for full installs too.
Use this trial first. It swaps only the service and leaves the installed UI in place.

## Shared SDK code

This host pins individual crates from [vulcan-sdk](https://github.com/vulcan-forge/vulcan-sdk)
by full Git commit in `Cargo.toml` and `Cargo.lock`. Cargo fetches them at build
time. No SDK checkout or network access is required on the installed robot.
Keep every SDK dependency on the same revision. To upgrade, change all
the SDK `rev` values together, refresh the host lockfile with `cargo check
--all-features`, and review both the dependency tree and lockfile diff.

Run `cargo test --locked --workspace --all-features` in the matching SDK checkout
as well as the host checks below. Cargo does not run tests belonging to
dependencies. Run the SDK's `tests/kiosk-compat/check.mjs` against this checkout
to exercise the Studio wire contract. Use the SDK checkout for camera
benchmarks with `-p vulcan-camera`. The installed kiosk owns authorization,
motion sequencing, QA, telemetry scheduling, local audio, relay and updates.

## Feetech bench commissioning

Use an isolated bench supply and supported, unloaded motors with torque already
off. Power down before changing wiring. Use the unprivileged kiosk account
with the normal host stopped. The command takes the host and serial locks
and refuses to run during updates. No Studio, LAN or kiosk control request
can call this mode. Only the 1,000,000 baud STS setup is supported.
Keep the commissioned robot disconnected during bench ID changes.

```text
sourccey-host --feetech-ids left scan 1
sourccey-host --feetech-ids left split 1 20 --bench-all-may-change
sourccey-host --feetech-ids left assign 20 gripper --isolated
```

These examples are independent operations. **Only scan is read-only.**

* `scan` records five addressed model reads, including repeated responses,
  status codes and undecodable bytes per window. Identical replies may
  overlap electrically. Silence or a single response cannot prove isolation.
* `split` is an experimental attempt to separate a shared ID. Select an
  unused temporary address from 20 through 39. The first acknowledgement
  advances the Python torque-off, unlock and ID-write sequence. There is one
  ID write and no baud change. **All, some or none of the listeners may
  change their persistent ID.** The command attempts to relock both addresses
  even on errors. It reports `both_addresses_respond` only after readback.
  This cannot determine the number of motors, their order, or which motor
  changed. This experiment has only been tested against simulated buses.
* `assign` requires physically isolating the intended motor. Use the joint
  names in order below. The tool checks the model and derives the final ID
  from the side and joint. A matching model alone cannot establish the joint.
  Use this isolated workflow for deterministic commissioning.

| Joint | Left | Right |
| --- | --- | --- |
| shoulder_pan | 1 | 7 |
| shoulder_lift | 2 | 8 |
| elbow_flex | 3 | 9 |
| wrist_flex | 4 | 10 |
| wrist_roll | 5 | 11 |
| gripper | 6 | 12 |

After any error, keep motion disabled. Isolate and check the motors for
actual IDs and EEPROM lock state before further writes. Confirm the final
layout after a power cycle, then verify calibration before enabling control.
The original Python `setup_motor` assumes one motor and continues with a
baud-rate write. Its broadcast scan collapses repeated ID keys. Neither
reply order nor the split experiment supplies a unique device selector.

## Try the prebuilt package

Use an already provisioned 64-bit Pi 5 running the current kiosk service with a
saved robot ID, a functioning systemd unit, hardware aliases and libzmq5. Check
the original kiosk is idle or observing with actions off. Keep drive power
isolated for the first trial. The installer refuses active sessions. There is
no need to flash the Pi, install Rust or fetch model packages.

Copy the trusted archive to the Pi. Extract and run from a new directory.

```sh
mkdir sourccey-trial
tar -xzf sourccey-native-lean-arm64.tar.gz -C sourccey-trial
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

The archive includes a read-only memory sampler. As the kiosk login user,
run `python3 measure_pi.py --seconds 120` before the trial and again during
it under the same load. Check system headroom, swapping and both service
groups. Record another sample with Studio receiving all cameras. This
service-only trial keeps the previous touchscreen. Use the matching UI
build to evaluate the touchscreen changes.

The installer runs an unprivileged codec and ZeroMQ self-test before switching.
A temporary systemd override replaces the single host process. The installer
checks for a fresh native response with actions disabled, and removes the
override and restarts the previous service if the startup check fails.
Service readiness does not imply working hardware. Inspect sensor status
and compare the actual image from each camera in Studio. Keep commissioning, pairing, updates and drive disabled. A matching branch
UI can also run individual sensor QA. Older screens may lack those controls.

```sh
journalctl -u sourccey-host -b -n 80 --no-pager
sudo python3 native_trial.py rollback
```

The override also disappears on reboot. The trial leaves the native
profile copies and the inactive trial binary in place. It preserves original
pairing and calibration files. The installer uses the
system Python for preflight and rollback. The standalone control service has
no Python dependency.

## Integration

- `control/` owns the active hardware session. The standalone supervisor runs
  the kiosk protocol on `/run/sourccey-host/control`. The private audio socket
  serves local ALSA checks. The independent service holds the same
  `/run/sourccey-motion.lock` as the previous host.
- `drivers/` provides local audio diagnostics and exposes SDK drivers
  for Feetech serial I/O, lgpio wheel PWM and lift control, MCP3008
  feedback, five V4L2 MJPEG capture slots, BQ34Z100 battery readings,
  LSM6DSOX and LIS3MDL sensing and LD19 scans.
  Cameras require 320 × 240 MJPEG. Other camera and IMU variants need separate
  validation. The optional lift and PWM driver needs liblgpio.
- The SDK arm crate validates saved arm and lift data. `maintenance/` handles
  standard fixture calibration, supervised end-stop searches, torque release,
  factory QA and live previews. All use the host's local control socket.
  Start with `maintenance/motion.rs` for sequencing. Its `motion/` modules
  separate endpoint search (`sweep.rs`), powered feedback (`feedback.rs`)
  and return to a known pose (`return_ramp.rs`). The two-arm regression in
  `motion/tests.rs` uses the simulated serial peers in the SDK arm crate's `motors/simulation.rs`.
  Coordinate conversion lives in the same crate under `calibration/homing.rs`. The verified
  two-arm EEPROM and profile transaction lives in `maintenance/homing.rs`.
- The SDK connector validates ranges and tracks independent monotonic leases for each
  arm, base and lift. Touchscreen drive is exclusive. Commands require fresh
  deadlines and expire within 500 ms. Explicit stop disarms actions. Arm
  position holds and torque release have different physical effects.
- `networking/` exposes SDK UDP discovery on 42111, Studio protocol 3 on
  ZeroMQ 5555/5556, and an optional paired Vulcan App relay. The relay checks
  the saved host, robot and session. It rejects unsupported remote events.
  LAN identity is an IP address, not individual authentication. Never expose
  these ports on a public network.
- `telemetry/` holds the latest samples, with freshness and errors. The host
  skips camera serialization without writable consumers. Studio, relay or
  QA frame requests restore full-rate retention on the next valid capture.
  For one second after the last request, the host retains every frame. It
  then keeps at most one JPEG per 100 ms for four seconds to support quick
  reconnects. At startup and after five seconds with no reader, the interval
  is 300 ms. The first cached frame can therefore be older after a long idle.
  Health checks never raise the rate. Skipped frames do not change timestamps
  or sequence numbers, and the 500 ms freshness limit still applies. All five
  cameras on the test Pi offered only 30 FPS at 320 × 240 MJPEG. Capture and
  validation continue at that rate, so USB bandwidth is unchanged.
  Idle kiosk reports read health flags directly. A bounded channel
  keeps capture, status file writes, TLS and JSON encoding off the motor path.
  The PWM refresh target is 50 Hz. Observation scheduling targets ~15 Hz
  while disarmed and ~30 Hz when armed. These are scheduling targets only.

A synthetic Pi 5 comparison fed five slots 24 KiB JPEG-shaped buffers at
30 FPS over 500 simulated seconds. The previous 100 ms idle policy retained
25,000 frames and the new policy retained 12,500. Median loop time across
seven alternating runs went from 18.14 to 9.64 ms. With a reader on every
capture, both versions retained all 15,000 frames in a separate 100-second
workload. This measures validation and storage only, excluding USB, locking,
scheduling and transport. Whole-system CPU and power savings are unproven.

### Studio and data compatibility

Use Studio's standard discovery and connection flow. Agents go through
Studio's authorized robot tools. Hardware grants remain local. The native
host uses the current Studio protocol 3 positive-up shoulders, normalized
joints, and grippers from 0 to 100. Protocol 2 commands are rejected.
Run `sourccey-host --schema` to inspect the ordered 16 state keys and 18
action keys, including the two torque flags. Missing groups stay absent.
Base velocities report commands, not measured odometry. The connector can
open an observation-only session using clocked telemetry while cameras and
joint feedback are starting. No synthetic joint data is published.
Each LAN motion packet requires a matching device, boot and mapping revision,
a fresh 16-byte ID and a deadline within 300 ms. Before Control Robot, grant
Studio only the parts you intend to use. Stopping clears all grants. A
previous Studio build can observe but its unbound commands cannot move the robot.

No datasets, training, replay or models run on the Pi. The desktop owns
dataset conversion and persistence. The tests exercise the Studio v1 decoder,
command encoder and local sockets. They do not certify exported datasets.

### Investigating missing motor readings

Check the host journal for the current boot with
`journalctl -b -u sourccey-host -g 'observation only|unavailable'`.
A startup line with a joint name, encoder count and range means the
servo responded outside its calibrated interval. These counts describe
startup, and can differ from the current resting pose. The passive
observation omits an invalid joint while retaining valid peers. A failed
six-servo bus read clears all six readings on that side.

At the resting edge of the standard left shoulder or centered right shoulder,
startup and saved-profile QA accept up to 100 ticks of static settling
on commissioned arms. Raw samples must still agree within eight ticks
before torque enable. The initial hold targets the saved endpoint. During
take-up, the SDK tracks the smallest measured sag plus eight ticks of
jitter. Once that fits inside the normal 25-tick powered feedback band,
the larger allowance stays closed until the next enable. Calibration fixture and write checks retain their original
eight-tick band. Raw diagnostic counts remain visible. In-range readings
keep their measured hold positions. Outside readings within that tolerance
map to the verified endpoint. Fixture checks use the same resting edge
before and after the lift sweep, and still assess stability from raw ticks. Larger discrepancies,
the opposite edge, and other joints retain the strict startup interlock. Keep actions
disabled pending a supervised inspection of the resting pose and saved
calibration. Never widen travel limits to make the dashboard appear healthy.

## Full branch install and factory QA

The trial never enables actuator maintenance. To test the matching kiosk
on a separate development image, run `python3 setup/setup.py --build` from
the checkout as the Pi user. A plain setup may fetch a previous release.
Use a private test LAN. The installed unit enables LAN observations by
default. Set `SOURCCEY_NATIVE_LAN=0` in `/etc/sourccey-kiosk/native.env`
to keep the full installation local. Restart the service only when idle.

The default configuration supports individual sensor QA. A trained operator
must verify the fixture, independent power cutoff, emergency stop, motor
limits, GPIO chip identity, wiring and polarity before enabling powered tests.
Secure the base with wheels clear and support both arms against a drop.
Allow full travel. Keep everyone outside the motion area.

Open **Settings > Calibration** on the installed Kiosk. Local maintenance
no longer requires an environment switch. Both arms are checked before
torque release. For supervised powered bench work, set
`SOURCCEY_NATIVE_GPIOCHIP` in `/etc/sourccey-kiosk/native.env` to the verified
RP1 chip number for the lift and wheels. A GPIO setting also makes base
control available to the host. Keep network control and relay disabled.
Remove these overrides and restart the idle service after testing.

1. From **Settings > QA** test the IMU, battery, speaker and microphone, LiDAR
   and five cameras individually. Confirm live images and actual sound separately.
2. **Robot > Calibrate > Calibrate** is local commissioning. Support
   both arms in the pictured pose and verify torque is off before tapping.
   This writes both arms' homing offsets and default limits to servo EEPROM.
   An incorrect but stable pose can misalign the entire travel range.
   The host checks stability for one second and derives the original physical
   encoder coordinate from the old offset without first clearing limits.
   Homing accepts all 4096 raw positions, including readings outside the
   previous profile. With torque off, a change from 4095 to 0 is one tick.
   Powered trajectories stay within the programmed interval and never wrap.
   It verifies the saved profile and reads back the settings before completion.
   The existing lift calibration is retained. No powered movement is requested.
   All arm maintenance uses individually addressed reads, including the
   post-lift fixture check, homing, QA, sweeps and return. Stationary reads
   allow five retries on damaged or missing replies and ten for the EEPROM
   limits and offset block. The reader skips noise, damaged frames and
   unrelated packets within the same deadline. A corrupt current with the high bit
   set fails the check instead of being interpreted as a small current.
   During powered travel and torque confirmation, the six motors and all
   retry attempts share one 20 ms read deadline. A valid servo fault or
   expired budget stops the operation. Read retries never repeat a goal,
   torque or EEPROM write. Check the host journal for motor and register
   details. Normal steering keeps its single grouped read and deadline.
   Check **Robot > Logs** for motor readings and the last job error.
3. **Advanced** opens the powered calibration dialog. Verify the pose,
   support and clearance, then tap **Calibrate**. The host checks torque
   and stability with both arms released. As in Python, it measures the
   vertical lift first and computes both arm offsets from a fresh, stable
   pose after the lift stops. Each movement restarts the stability check
   when it exceeds the eight-tick tolerance. The host allows up to 40
   samples to find a stable one-second window. An old out-of-range reading
   is valid input to homing. It cannot be used as a powered goal. If an arm leaves the
   supported pose by more than the existing 45-tick fixture tolerance
   during the lift, the host stops before any arm writes. The new lift
   measurements and default arm frames are saved together before the
   arm sweeps. The host rechecks the frame and supported pose immediately
   before powering each arm. Secure both arms against a fall throughout
   travel, including on cancellation or fault. Contact with an obstacle
   can resemble a mechanical limit.

   **Staggered motion** applies to Advanced calibration on the updated
   touchscreen. Confirm that both arm paths stay clear of each other and
   the surroundings throughout their full travel. The host cannot sense
   obstacles or certify clearance. The left pan returns to center first.
   The right worker waits at least three seconds after verified left lift
   movement and until the left shoulder has reached its working height.
   It then checks the right fixture and starts the right pan. The right
   arm waits for the left to finish each corresponding joint before
   starting it. The left shoulder returns home only after the right
   shoulder has finished its lift survey and returned to its working pose.
   Powered waits monitor pose, current, torque, command echo and consent.
   A fault or lost lease cancels both sweeps. Both arms can drop when
   torque releases. The host saves measured travel only after both arms
   are back at their fixtures with torque off.

   The initial confirmed `homeFull` request opts in with
   `staggeredArms: true`. Heartbeats cannot change this choice. Older
   clients, `full`, factory QA and the existing Rust `Bench::run` entry
   point keep their previous sequential behavior.

   Each direction uses the Python travel budget. Pan and elbow use up to
   40 steps of 50 ticks, wrists 25 of 50, jaw 33 of 50, and shoulder lift
   38 of 100. Commands stop at the programmed bound if reached first.
   Both shoulder lifts use 50 ms between commands during open travel,
   checking after 25 ms when lagging. The next command can advance at
   most 50 ticks after 25 ms or 100 after 50 ms. The 100-tick lead over
   the measured position still limits actual speed under load. The final
   approach and other joints keep the 100 ms cadence. Every sample checks
   current, position, torque and goal echo. A missed move gets the rest of
   the 100 ms before counting a stall.
   Advanced calibration sets the two STS3250 acceleration bytes to 180
   on each arm for its sweep, matching Python's shoulder and elbow setup.
   It verifies the volatile setting with torque off, then restores the
   previous values after release, including on cancellation. The host logs
   shoulder controller settings before enabling torque. For completed
   searches it also logs command count, sample timing, peak current and
   how often the 100-tick lead limited a shoulder command.
   A current reading above 75 (375 for shoulder lift) ends the active search.
   During a search, forward motion through the target counts as progress,
   even if the absolute distance to the target grew between samples.
   The measured position sets the endpoint, clipped to the programmed range.
   A stable stop on the last available step also counts. For example, a pan
   reading of 1048 can be valid when the last command was 988. No distance to
   the requested goal or percentage of nominal travel is required. A quiet
   stall before the last step, reverse drift, missing torque or an unconfirmed
   goal aborts the sweep. Review new limits before operating the robot.

   Returns follow the Python linear ramp over 30 intervals, starting at
   the raw encoder reading even if the motor coasted past the last legal
   command. Only the transmitted goal is clipped. Shoulder lifts advance
   every 50 ms during the return. The initial hold, settling checks and
   other joints use 100 ms intervals.
   Longer moves use extra intervals to keep each step within 100 ticks
   for shoulder lift and 50 for other joints. Each moving step reads the
   active motor's position before writing and its goal after the wait.
   Feedback still checks all six positions, currents and torque states.
   The first hold at the stop checks current and travel. Stall counting
   starts after the first inward command. If feedback lags, the ramp
   issues partial steps to stay within 100 ticks of the encoder. Reverse
   drift does not count toward travel. The host monitors at least 500 ms
   of settling after sending the final target. For the first two 100 ms
   samples only, a shoulder can coast up to 90 ticks past the target.
   The extra allowance only applies where the programmed range has room.
   No goal or saved limit changes. The third sample must be back within
   45 ticks. The approach, 110-tick jump check, current limits and final
   stability requirements still apply. A joint still approaching
   that pose can take up to 300 ms more to meet the same stability check.
   The last three readings must stay within 45 ticks of home and span at
   most eight ticks. The host also verifies the final pose of all six
   joints, the commanded goal, holding torque and current. An early stall,
   excess current, lost consent or missed deadline aborts the operation.
   Both arms must still match the original fixtures before the host
   commits verified measured limits and centers the
   right shoulder encoder frame. A failed sweep can leave the verified home
   defaults in place. Do not use the robot until calibration is verified.
   If homing-pending.json remains in the calibration folder, keep motion off.
   Preserve that journal and profile.json for supervised recovery. Compare
   both arms' hardware settings with the journal before restoring a matched
   profile. Removing the journal alone cannot repair a partial write.
   The host intentionally keeps the installed travel and protection limits,
   retains separate serial ownership and preserves the Studio protocol 3 mirrored jaw
   mapping. Connection-time PID writes and automatic EEPROM unlocks for
   routine torque changes stay disabled. Servo faults stop calibration.

   Run the RC50 regression from the robot directory on Linux with
   `cargo test --locked --release rc50_ -- --test-threads=1`. The tests
   run the advanced workflow with simulated lift feedback and Feetech
   serial ports. They reproduce the 3800 to 3822 shift on the left, retry
   from 3822, and check the verified home, both sweeps, release and reload.
   Run the RC51 crossing regression with
   `cargo test --locked --release rc51_ -- --test-threads=1`. The simulated
   right shoulder moves from a modeled 3920 to the observed 3929 at goal
   3921, then coasts to 3936. The test checks the first inward command,
   both arms' measured limits, torque release and reload. A second replay
   starts at the lift and checks the logged shoulder offsets before and
   after homing as well as the final profile.
   Run `cargo test --locked --release rc52_ -- --test-threads=1` to replay
   the right shoulder reaching 1644 on its return to 1669 with both
   schedules, including a cancellation case. Run
   `cargo test --locked --release rc52_timed -- --ignored --nocapture` for
   wall-clock timing on simulated buses. The movement, load and clearance
   of real arms still require supervised physical validation.

4. Full QA checks the IMU and verifies saved calibration against the lift
   sensor, servo settings and two stable arm samples. Only a missing profile
   triggers the factory standard, advanced and standard calibration sequence.
   A damaged profile stops QA. QA then jogs twelve joints and tests lift feedback.
   Confirm all six wheel directions visually. A pass means commands completed.
   The robot has no wheel feedback in this test. Sensor checks follow.
   On host startup, both local audio switches default on where policy permits.
   Disable either in **Settings > Audio** for the current session. Startup
   opens no audio stream. Confirmed QA listens for two speaker tones during
   a three-second local capture. It never saves, streams or replays the
   microphone sample. A pass verifies an acoustic path, not sound quality.

   During the first five lift samples, before forward progress, QA can
   pause the drive once for a reverse reading of up to four ADC counts
   and two normalized units. With power off, it allows five 20 ms intervals
   for two consecutive readings inside the original limits. This uses the
   existing 15 samples and keeps the original target. Persistent reversal,
   excess travel or another reversal after resuming fails QA. The final
   displacement must exceed four counts after a pause or two otherwise.
   Logs include raw samples and the zero-based index of any pause.

   Shoulder pan QA checks for at least seven encoder ticks in the commanded
   direction on each leg. After all 24 samples, a pan may finish up to 22
   ticks short if the final three samples span at most two ticks and stay
   between the starting position and target. The log marks these passes
   with `settled_short=true`. The normal overshoot and travel checks remain.

   **Settings > Logs** shows recent maintenance events newest first. Use
   **View robot logs** on a failed QA or calibration result. Each QA run
   includes start and end markers, section outcomes and elapsed times.
   Arm moves record outbound and return encoder samples in ticks and the
   normalized target error. Samples follow the existing 50 ms polling delay
   plus bus latency. Joint traces are printed after the release attempt.
   Wheel events describe commands only. Camera logs contain frame counts,
   never images. Clearing logs hides older journal entries in the kiosk.
5. Stay on the screen. Stop on any unexpected behavior. The Rust worker checks
   for cancellation and a 1.5 s UI heartbeat lease between operations. This is
   not a measured stop time. Use the independent cutoff for emergencies.

A completed calibration replaces `~/.local/share/sourccey/calibration/robots/profile.json`
atomically after both arms and the lift validate. Later QA failures do not undo
that commit. Keep a backup. Check status after cancellation, power loss or a
restart. Measure actual stop latency and inspect the fixture before enabling
any network control. Remote audio, mixer control and some hosted actions are
still incomplete. See the repository's `docs/robot-runtime.md` for migration.

### Reusing the calibration code

Keep serial access in the supervised host. The Rust `Bench::run` entry point
remains sequential. `Bench::run_with_cadence` accepts the confirmed motion
plan for `homeFull`. Both paths use the same single-arm implementation.

| Module | Responsibility |
| --- | --- |
| `drivers/motors` | Own a port and perform checked Feetech reads, writes and torque transitions. |
| `maintenance/motion/feedback.rs` | Validate feedback, current and missed steps. |
| `maintenance/motion/sweep.rs` | Search for a measured endpoint. |
| `maintenance/motion/return_ramp.rs` | Return to a pose and verify settling. |
| `maintenance/motion/paired.rs` | Coordinate two scoped port owners, serialize lease checks and cancel peers. |
| `maintenance/homing.rs` | Validate frames, update offsets and commit the profile. |

For a new robot, define its working poses and allowed phase overlap before
enabling paired sweeps. Exercise the motion plan with simulated ports,
including an error on each side and cancellation during overlap. Keep
the progress callback on the owner thread and the final save after both
workers have returned.

## Dedicated LAN command channel

With both SOURCCEY_NATIVE_LAN and SOURCCEY_NATIVE_LAN_CONTROL enabled,
a successful TCP 5560 bind advertises telemetry.capabilities.native_control_v1
on LAN observations only. Existing protocol 3 clients keep their usual
5555 connection. An observation-only trial does not open the new listener.
Keep the ports on a private, isolated LAN. The connector binding identifies
a particular host boot and provides no client authentication.

On a dedicated TCP connection, Studio first sends the length of the ASCII
device:boot:revision binding as a big-endian u16, followed by that binding.
The host replies with byte 1 on a match and closes on a mismatch. Every
subsequent packet is one u16 length followed by a protocol 3 action (1–4096
bytes). The existing connector and hardware owner check expiry, replay IDs,
grants and component ownership. The transport cannot enable motors.
Eight peers at most can each have one command pending dispatch. A pending
command expires after 100 ms even if its wire deadline has not passed.

Each 13-byte reply contains a one-byte disposition (1 accepted or 0 rejected),
the complete packet's reception time in host Unix milliseconds (u64) and
the interval through dispatch in microseconds (u32), all big-endian.
Replies are ordered. Acceptance does not confirm physical motion or stop.
Never retransmit a command after a missing reply.

Run cargo test --locked --test native_control for loopback checks. The
ignored control_fixture test uses a mock hardware owner for Studio tests.

## Universal Robot Connector camera previews

### Native Rust camera stream

With LAN observations enabled, the host attempts to open a dedicated TCP
listener on 5559. Only a successful bind advertises
`telemetry.capabilities.native_camera_v1`. Use one Studio viewer on a trusted
LAN. The profile identifies the current device and boot. It does not
authenticate clients. Keep this port private like 5555 and 5556.

The Studio camera client sends a newline-terminated ASCII request of at most
448 bytes including the newline. It supplies its verified connector binding,
the same camera rates as below and a strictly increasing positive u64 nonce.

    device:boot:revision preview front_left:12,wrist_left:3 1
    device:boot:revision preview - 2

Each renewal gets an immediate clock reply with an empty frame list. A dash
pauses all native JPEG delivery, including the baseline, until new demand.
Camera health, sensor data and available motor state continue on 5556. While
the client is active, LAN telemetry includes `native_camera_active: true` and
protocol 3 omits JPEGs. The relay keeps original images. The camera socket
cannot accept control commands. The 5558 rate channel has no effect on 5559.

On the native stream only, an omitted camera stops sending JPEGs on
renewal. Older subscriptions keep at least three original slots per
second per requested feed. Protocol 3 and relay scheduling are unchanged.

A reader that sees both `adaptive: true` and `onDemand: true` may append
`photos=0` after `adaptive=N` before the nonce. This uses a single preview
budget per camera, including quiet feeds below 3 FPS. A nonzero decimal
mask requests the next original JPEG for each selected feed, even on an
exact repeat. Bits 0 through 4 identify front left, front bottom, front
right, wrist left and wrist right. Each bit must select a subscribed feed
and clears after sending its full JPEG. For example, request a front left
photo while viewing video with

    device:boot:revision preview front_left:12 avc=0 adaptive=0 photos=1 8

Replies start with a big-endian u32 JSON header length (up to 4096), then
UTF-8 JSON and the concatenated JPEGs in header order. The header contains
`binding`, `nonce`, `receivedMs`, `sentMs` and `frames`. Up to five frames
each give `name`, `bytes` (maximum 1 MiB), `capturedMs` and `preview`. A true
preview flag identifies a reduced image. All timestamps use the same
host monotonic clock. Capture time comes from the retained V4L2 sample,
including after resizing. Drivers without a monotonic sample timestamp use
the host's dequeue time. Neither clock synchronization nor this fallback
measures physical glass-to-glass latency exactly.

A requested camera wakes the native socket worker directly on capture.
LAN observations renew a 500 ms presence lease. The worker retains only
one pending bit per camera and reads the newest shared capture when ready.
Each feed spends its own rate budget. When multiple images are ready
together, the highest requested FPS is sent first, with stable ties.
A socket write already in progress runs to completion.

For on-demand adaptive JPEGs, the sender schedules only a due capture
and wakes immediately when the resize completes. Each feed allows one
resize in progress. A newer scheduled capture can fall back to the
original when busy. A changed profile, photo request or hidden feed
invalidates the old result. In a JPEG-only grid, a single feed requesting
at least 12 FPS can retain 12 FPS at the lowest remote resolution.
Local socket pressure and lower viewer requests still limit delivery.

The encoder shares capture buffers until its input write finishes.
Only exclusively owned output buffers can be reused. The default capture path
and FFmpeg pipes still involve copies. To check allocation reuse without
opening hardware, run
`cargo test --locked -p vulcan-camera --features host --lib benchmark_packet_reuse -- --ignored --nocapture`.

A 200 ms write stall, invalid request, socket close or two
seconds without a renewal ends the session. The next LAN publication returns
to ordinary protocol 3. No other robot service must restart.

Run `cargo test --locked --test native_camera` for loopback tests. The optional
`cargo test --locked --test native_camera camera_fixture -- --ignored --nocapture`
prints a random loopback address and accepts the synthetic binding
`test-01:test-boot:sourccey-v1-p3-mirrored` for a Studio integration run.
No hardware is opened.

### Adaptive playback

When the header advertises `adaptive: true`, a reader can append
`adaptive=0`, `adaptive=1` or `adaptive=2` after any `avc=N` and before
the nonce. The stricter of this request and local congestion controls
supplemental JPEG scaling and the H.264 profile on renewal. The three
video profiles target 400, 240 and 120 kbit/s at 320 × 240, 240 × 180
and 160 × 120 respectively. Profile changes have a three-second
cooldown and start a new keyframe chain. The active encoder keeps working
during launch. Obsolete launches are discarded. The encoder scales
JPEGs during decode and packed YUYV in FFmpeg. Original photo slots
remain full size.

The suffix also opts into byte-exact original JPEG repeats. Each repeat
carries a new `capturedMs`, zero bytes and `repeatMs` naming the preceding
original capture for this feed. The first sample at least one second
after the last full payload refreshes that payload. Hidden cameras and
disconnects discard references. A reader without the suffix always
receives complete images. Protocol 3 and the relay are unchanged.

With FFmpeg and ffprobe available, run
`cargo test --locked -p vulcan-camera --features host --lib adaptive_encoder_outputs -- --ignored`
to check all three profiles with synthetic JPEG and packed input.

### Optional hardware H.264 previews

The host defaults to JPEG. On a system with a verified hardware encoder
and FFmpeg on the service PATH, set `SOURCCEY_H264_ENCODER` to one of
`h264_nvenc`, `h264_vaapi` or `h264_v4l2m2m`. VAAPI uses
`/dev/dri/renderD128`. The FFmpeg build and device permissions must
support the chosen backend and low-delay encoding. Do not assume encoder
availability from the board model or a desktop GPU. Unset the variable
to disable. No codec process starts during Kiosk startup or idle viewing.

After the host advertises `h264: true` in the native camera header,
Studio may request one eligible camera at 8 FPS or more by inserting
`avc=N` before the nonce. N is the camera index from zero through four.
A persistent low-delay Annex B encoder can use all preview slots with
on-demand stills. Legacy readers retain the three original JPEG slots.
By default the host decodes each selected 320 × 240 camera JPEG into a
reused planar YUV 4:2:0 buffer on a separate thread. At full resolution
4:2:0 inputs decode directly into their destination planes. For 4:2:2
the worker averages adjacent chroma rows. Other layouts and smaller
profiles use a reusable YCbCr scratch buffer. The worker converts JPEG
full range to video range before writing the planes to FFmpeg. This sends
115,200 bytes per 320 × 240 image instead of 230,400 for RGB.
The optional packed camera path below skips this decode.

To compare both paths on synthetic frames using a software encoder,
run `cargo test --locked -p vulcan-camera --features host --release --lib benchmark_planar_input -- --ignored --nocapture`.
The benchmark times JPEG decode through receipt of each encoded packet
after 20 warmup frames. It excludes camera capture, networking and display.
Measure CPU cost and bandwidth on the target hardware before enabling
this option for customers.

Only one video job can be outstanding. Busy encoders leave newer frames
as JPEGs. On failure or a 300 ms stall, JPEG delivery continues and
renewals retry encoding after 1, 2, 4, 8 and then 16 seconds. A successful
coded frame resets the delay. Launch and replacement cleanup run outside
the socket loop. The sender releases the child process on idle or disconnect.
An optional software-only test uses a debug build and FFmpeg with libx264.
From the robot directory run

```sh
SOURCCEY_H264_ENCODER=test_libx264 cargo test --locked --test native_camera -- --ignored --nocapture camera_avc_fixture live_encoder_recovery_and_switch
```

#### Direct camera input

On a validated camera with both MJPEG and packed 320 × 240 YUYV at 30 FPS,
set `SOURCCEY_H264_RAW_CAMERA=front_left` alongside a working hardware
encoder. Use one exact camera name from the native stream. Unset this
option to keep MJPEG capture. No additional camera device is opened.
The configured camera must support MJPEG for startup and recovery.

After Studio selects this feed for H.264 and JPEG readers have been absent
for one second, the existing V4L2 owner stops its MJPEG stream before
requesting YUYV. Mode transitions can cause a brief gap. Only tightly packed
640-byte rows are accepted. Video slots pass the captured bytes directly
to the encoder as `yuyv422`, skipping both JPEG compression and decoding.
Full-size slots convert the original capture into a JPEG on the same bounded
worker. It reuses the source timestamp and never sends raw pixels to Studio.

On validated 64-bit Linux hosts, set `SOURCCEY_H264_DMABUF=1` alongside
the raw camera setting to try read-only DMA-BUF exports. This is disabled
by default. Look for the export status in the host log. The camera owner
requests four buffers and keeps at least two available to the device.
Only a dequeued buffer can be leased. The encoder brackets its CPU read
with DMA-BUF synchronization and releases its handle after the pipe write
or JPEG conversion. The owner requeues the buffer after the last reference
drops. A busy pool or unsupported export uses ordinary copied MMAP input.
Synchronization failure retires the raw path. The FFmpeg stdin write
still copies data. No GPU surface import is assumed.

Validate on the intended camera and board with five live feeds, a photo
request, a stalled viewer, disconnect and reconnect. Check for fresh
images, stable capture cadence, and a return to MJPEG for ordinary readers.
Unset `SOURCCEY_H264_DMABUF` to restore the default raw input path.

A QA, protocol 3 or relay reader takes precedence and requests camera JPEGs.
Idle or lost native demand also restores MJPEG. The camera thread latches
a failed raw probe until the host restarts. If no raw frame reaches the
encoder for two seconds, it releases the process and continues JPEG delivery
while retrying with MJPEG input for that connection. The ordinary 300 ms
deadline applies after submission.

Raw mode increases USB traffic to approximately 4.6 MB/s for this camera
at 30 FPS. Confirm the USB budget, image quality, mode switching and
hardware encoder latency on the deployment hardware before enabling.
For synthetic validation only, use a debug build and FFmpeg with libx264.

```sh
export SOURCCEY_H264_ENCODER=test_libx264
export SOURCCEY_H264_RAW_CAMERA=front_left
cargo test --locked --test native_camera camera_avc_fixture -- --ignored --nocapture
cargo test --locked --test native_camera unsupported_raw_capture -- --ignored --nocapture
```

The Studio five-camera fixture also accepts `SOURCCEY_H264_RAW_CAMERA`
when `KIOSK_AVC_FIXTURE=1`. It supplies synthetic YUYV frames to the Kiosk
encoder and uses no physical cameras.

### Protocol 3 fallback

When LAN observations are enabled, the native Kiosk host attempts to bind a
separate ZeroMQ PULL socket on TCP 5558. If neither camera socket is
available the host preserves the full observation stream. Only a successful bind advertises
`telemetry.capabilities.preview_v1` on the LAN. Use a trusted LAN with
one Studio viewer. The profile identifies the device and boot but does not
authenticate clients. The LAN observation stream is shared.

Studio sends a single ASCII frame once a second over a dedicated PUSH socket.
For example, a session with the binding `dev:boot:revision` can send
`dev:boot:revision preview front_left:12,wrist_left:3` or
`dev:boot:revision preview -` for idle. Allowed rates are 1 to 15 FPS per
built-in camera. Wrong bindings, duplicate names, malformed and oversized
requests are ignored. After two seconds without renewal, full observations
resume. Preview demand never grants control or extends a motion lease.

Both paths share a scheduler. For interleaved previews the host staggers 5 full
images per second per camera. Above 8 Mbit/s or after repeated blocked sends,
that target drops to 4. Supplemental previews are capped at 12 total FPS per
camera with 240 x 180 JPEG quality 32, then 8 with 160 x 120 quality 24.
Three clean one-second windows below 6 Mbit/s restore one level. These are
targets, not hard bandwidth limits. A separate worker accepts one batch at a
time. If a smaller frame is unavailable or late the publisher uses the current
original. The cloud relay, QA, device capture, and full-size images are
unchanged. A reduced image carries `video[name].preview` and its own age.

Run `cargo test --locked -p vulcan-camera --features host five_feed_wire_budget -- --nocapture` for simulated
wire sizes and `cargo test --locked -p vulcan-camera --features host --release --lib benchmark_preview -- --ignored --nocapture`
for codec timing. See below for the Studio loopback test environment.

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
python3 package.py target/release/sourccey-host sourccey-native-lean-arm64.tar.gz
cargo test --locked --release --lib codec_benchmark -- --ignored --nocapture
```

Set `STUDIO_BRIDGE` to the absolute Studio `scripts/robot_bridge` directory
and `STUDIO_PYTHON` to its interpreter with pyzmq and protobuf. The Windows
fixture also needs `VULCAN_TEST_ZMQ` pointing to a trusted libzmq DLL.
Run `cargo test --locked --all-features studio_ -- --include-ignored`.
The opt-in manual ARM64 workflow exercises the native service without hardware.

The local host operation `checkHoming` uses the same confirmed maintenance session and heartbeat as standard calibration. It checks both arms at rest, servo settings, lift feedback, timed sweep feedback reads and proposed home offsets without writing a profile or servo registers. It cannot verify the physical pose, EEPROM writes or powered travel.
