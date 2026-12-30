# Shared robot runtime and desktop migration

`lerobot-robot-sourccey` owns the robot implementation, local drive mapping,
LAN host loop, command leases, WebSocket relay, telemetry and hardware cleanup.
Both `sourccey-host` on its own and the kiosk's supervised sessions call that
same runtime. The kiosk installs pinned revisions with uv; it does not copy or
maintain a second robot loop.

The kiosk's lightweight systemd supervisor owns session selection, confirmation,
local IPC and the hardware lock. It starts independently of the UI. Full setup enables an observation-only
background job after a short delay; this opens cameras and sensors without
constructing a motor controller. A read-only servo probe checks the 12 configured
servo IDs while actions are disabled. It does not gate local touchscreen startup. Local mode initializes
no cameras or cloud connection. The observation host starts the optional relay independently of motor readiness.
Explicit action enable initializes the motor controller in that same host;
viewing works without motor power or calibration. Cloud authentication and retries run outside the motor
thread and do not delay touchscreen startup. Pairing credentials and calibration
remain under the existing robot account; the UI only exposes pairing controls.

## Studio connector

The supervisor supplies the existing discovery UUID through VULCAN_DEVICE_ID.
A connector-aware host adds the same profile to LAN telemetry and the private
status sample. The touchscreen uses the offline copy of Studio SDK connector.ts.
Keep that file identical to packages/sdk/connector.ts when updating the contract.

Wait for observations, open Robot, then choose which parts Studio may control
before tapping Start Robot. Leaving everything unchecked permits observation
only from Studio. The host checks the LAN grant and each command binding.
Local touch controls still use the private socket. Stop Robot before changing
the selection. A new boot invalidates an unsubmitted selection.

The runtime pin in deploy/robot/runtime.json includes connector v1. Upgrade
the supervisor and runtime together. Older hosts retain legacy controls and
cannot enforce part selection. Confirm the access checkboxes appear before
using Studio. Use a matching Studio build for bound LAN commands.

LeRobot still owns hardware through the existing host. A future driver trial
can implement the same observation, calibration, grant, expiry, stop and
feedback behavior behind this boundary. Compare recorded and simulated
sessions first. Do not open a second hardware session alongside the host.

## Arm coordinates

Install the matching protocol 3 Studio and host together. On both grippers,
0 is closed and 100 is open. The runtime normalizes saved encoder limits
in memory. No calibration write is required for this change. Studio Reset
returns both arms and grippers to the calibration fixture pose. The kiosk
full calibration routine replaces limits and is a separate operation.

## Hardware connection verification

The host's observation session owns a read-only servo worker. It opens each arm
bus without a handshake and reads the model register for IDs 1–6 (left) and 7–12
(right), every three seconds. It never calibrates, writes a position, changes
configuration or torque, or creates the follower/controller. Port closure
explicitly uses `disable_torque=False`. The existing host hardware lock covers
this worker; no separate diagnostic process opens the devices.

Enabling actions first stops and joins the worker. If a port cannot be released,
actions remain disabled. During actions, connection status reuses actual motor
observations and adds no serial reads to the control loop. Disarming closes the
controller before restarting discovery. A missing reply marks only that servo
not connected; unavailable or stale readings remain unknown (10 seconds for
probes, 2 seconds for controller observations). A fresh host sample exposes the
12 individual results in `sample.motors`; the UI also rejects stale motor ages.
Older runtimes without that field continue to show motors as not checked.

IMU and LiDAR require healthy host telemetry; battery detection requires valid
battery data. Speaker status checks the host audio mapping when available and falls back to OS playback detection.
It does not measure sound at the speaker. No connection check enables actions.

## Control ownership and stopping

[Managed robot development](robot-development.md) switches only the UI while
retaining this installed host. Repeated dev starts cannot create more action
listeners, observation publishers or hardware sessions.

Local, remote and calibration jobs are mutually exclusive. Standalone hosts use
the same `/run/sourccey-motion.lock` as the supervisor and updater. Supervised
children validate the inherited lock rather than acquiring a competing one.
Session shutdown stops motion before closing telemetry, relay and devices.
A systemd restart can resume observation-only viewing, with actions disabled.
It never restarts motor control. Set `enabled: false` in the trusted
`/etc/sourccey-kiosk/observations.json` profile to disable automatic viewing.
**Stop robot host** under Settings → Developer Settings → Robot maintenance closes the entire job and
suspends automatic viewing until the next service start; the primary
**Stop Robot** button keeps observations running.

In the supervised host, the first valid command claims touchscreen control,
the existing LAN transport, or one particular cloud connection. Commands from the other source are ignored
and cannot renew its lease. LAN keeps its existing trusted-network LeRobot
protocol; it does not authenticate individual clients sharing that transport.
Run one authorized workstation on an isolated robot LAN.

The default watchdog is 500 ms. Malformed commands, heartbeats and rejected
sources cannot keep motion alive. Arm-only patches do not renew a previous
wheel/lift lease. A timeout or loss/change of the owning cloud connection stops
motion while action acceptance stays enabled. Fresh authorized input is required;
old movement is never replayed. Explicit remote Stop or a hardware failure disables
actions while the observation host keeps publishing cameras and sensors.
After explicit Stop, start accepting actions again from the kiosk.
Before the first control command, an idle relay may reconnect without claiming
hardware control. LAN and cloud status messages are not movement authorization.

Local release and expired presses still stop immediately. A delayed renewal
cannot reactivate an expired press. The desktop X/Y slew, speed levels, mixer
and motor driver remain unchanged; no additional startup ramp is enabled.

## Observation workers

The pinned Sourccey runtime processes JPEG encoding and Protobuf/JSON observation
serialization in separate bounded workers. The hardware thread hands off snapshots
and keeps sole ownership of motor access, slew, command arbitration and stops.
Each worker keeps one in-flight job and one replaceable pending snapshot. ZMQ
sockets stay on the host thread; LAN and cloud receive the same encoded packet.

Slow JPEG encoding does not prevent fresh joint/control observations. Video can
be omitted while an encoder is busy, fails, or produces an oversized frame.
`telemetry.video` reports per-camera encoded-frame health, age and
`frame_received_at_host_ms` (raw-frame receipt at the host, not exposure time).
Frames and completed state packets older than 500 ms are dropped. The original
host sample timestamp is preserved, and old action-generation results are ignored
after disarming or changing control ownership. Encoder and serialization errors
appear in service logs and `telemetry.observations`.

This change retains the 30 Hz control cadence, wheel mapper, transport formats and
watchdogs. Serial reads and camera snapshot retrieval still run on the hardware
thread. Actual Pi latency and boot times need hardware measurement. Full setup
or the bundled runtime repair installs the pinned package; a UI-only update
does not replace the Python runtime.

## Command wakeups and cadence

The pinned host waits on touchscreen/IPC and LAN command sockets, plus a bounded
cloud mailbox notification. New commands, releases and cloud connection changes
interrupt the wait. The earliest active command/base/lift or kiosk press deadline
also wakes the host, preserving stop behavior without waiting for another
observation tick. Renewals of a held kiosk key refresh its lease without causing
extra motor writes. Source ownership, deadlines, terminal remote stops and
expired-press rejection retain their existing rules.

The unchanged desktop mapper uses elapsed monotonic time for X/Y slew. Periodic
drive ticks and observation reads keep their existing 30 Hz default; additional
input wakes do not increase camera/joint-state reads or encoder submissions.
Only the owner thread touches motors or ZMQ sockets. Existing device calls can
still delay input processing; benchmark physical Pi latency separately.

## Cloud command contract

The WebSocket adapter runs in the Sourccey package and forwards only to the
shared host's bounded mailbox. It has no motor access and no ZMQ command socket.
The old standalone relay entry supports `--once` and `--ws-only` diagnostics;
use `sourccey-host` for control.

`robot.command.v1` retains its existing `command` object. Every cloud command
must now supply `command.expires_at_unix_ms`, a positive integer deadline on the
robot's wall clock, no more than 500 ms ahead (or the configured watchdog if
shorter). Raw Protobuf commands can carry the same field inside the payload.
For example, send `action: {"x.vel": 0.2}` with a freshly computed deadline of
estimated robot time plus 250 ms. Use observation `host_time_ms` to estimate clock
offset and account for network delay. Keep the Pi clock synchronized. Existing
cloud producers without deadlines must be updated before this runtime is used
for cloud driving; they receive `missing_command_deadline` instead of motion.
LAN LeRobot clients may retain their existing zero-deadline compatibility.

The host checks the deadline again immediately before dispatch. The applied
command's lease ends at its deadline or the watchdog, whichever comes first.
`robot.action_ack.v1` with `stage: "queued"` confirms receipt into the mailbox,
not execution or physical completion. Each mailbox holds at most one pending
command and one observation. A pending stop cannot be replaced by later motion.
New snapshots replace old ones; slow consumers do
not create a video backlog. The host sends independent copies to LAN and cloud,
so the cloud relay does not consume frames intended for the LAN workstation.

## Vulcan app connection

The runtime and Vulcan app implement `vulcan-robot/v1` with three connections:

| Channel                              | Endpoint                 | Corresponding LAN port |
| ------------------------------------ | ------------------------ | ---------------------- |
| Actions and control acknowledgements | `/ws/robot/actions`      | TCP 5555               |
| Observations, cameras and telemetry  | `/ws/robot/observations` | TCP 5556               |
| Events, audio and request responses  | `/ws/robot/events`       | TCP 5557               |

All three connections use WSS on the same public port, normally 443, and belong
to the same authenticated robot session. Separate connections allow independent
buffering for actions, observations and events. Discovery continues to use
pairing and HTTPS session lookup; it does not need another WebSocket port.
LAN discovery remains UDP 42111.

In the Vulcan app, open **Robot connections → Pair a robot**. Enter its single-use
code on the kiosk's pairing screen, selecting the same production/staging
environment. The kiosk stores the device credential privately in
`vulcan_app_credentials.json` under the existing LeRobot cache. Older desktop
credentials are retained separately and are not reused by this protocol.

Choose **Connect** on that robot in the app to view observations. No action
commands or ownership claim are sent by connecting. Explicitly enable
**Start Robot** on the kiosk to accept fresh commands through
that existing connection. Earlier commands are discarded. Touchscreen arrows and lift controls below the Robot page logs are available
in the same action session. The first kiosk/LAN/cloud source owns control until
an explicit stop and start; touchscreen release does not hand control to queued
workstation commands. Arrow keys/WASD drive the base and Page Up/Page Down or Q/E
move the lift. The runtime polls HTTPS `/api/v1/robot/session/active` outside
the motor thread. Device WebSockets authenticate with a Bearer header; browser
WebSockets use the owning workspace's HttpOnly cookie. URLs contain a session ID
and role, never a token. All three channels must connect before browser control
becomes ready. The app sends short-lived manual targets only after a deliberate hold with
actions enabled; releasing a direction sends zero. Enabling alone sends nothing.
**Stop Robot** disarms actions while retaining observations. A dropped connection or stale telemetry during driving stops control and
requires an explicit new start. Missing passive observations are marked stale.

The same controls are available in the robot's terminal as the kiosk login
account (or with `sudo`):

```sh
robot-control start
robot-control stop
robot-control status
robot-control status --json
```

`start` explicitly initializes motor control and waits for the host to confirm
action acceptance. It does not send movement or take over an existing control
owner. `stop` disables actions and keeps observations running. Both use the
existing supervisor; they never launch a second host. `status` is read-only.
After terminal activation, stop and start from the UI to obtain its touchscreen
control session. A normal service start or reboot still starts observations
with actions disabled. Use `systemctl stop sourccey-host.service` with sudo
when maintenance requires stopping the entire host, including cameras.

Observations carry real `robot.status.v1` JSON and the existing binary
`SourcceyRobotState` Protobuf, including JPEG cameras. Actions use the desktop
keyboard mapper and slew. Events carry bounded requests/results to the host's
existing event service; the WebSocket bridge never opens motor devices.

Full setup creates or migrates the default `/etc/sourccey-kiosk/events.json` profile. It maps the
default ALSA speaker/microphone, recording directory and persistent request
ledger. New installs default to playback and microphone enabled when permitted.
Use Settings > Audio to change either preference. Runtime 0.2.18 adds persisted independent
preferences, actual speaker volume and continuous microphone capture; see
[audio and listening integration](audio-and-listening.md) for its rollout instructions,
wire contract and commissioning requirements. Existing trusted profiles are preserved. Events are independent of motor ownership in viewing mode. Tune the trusted profile for production audio devices.
The event service binds loopback by default. Exposing TCP 5557 to a trusted LAN
requires an explicit `bind_host` and `allowed_peer_addresses` profile; the cloud
bridge continues to use loopback. LAN telemetry includes the event identity.

The Vulcan computer agent also recognizes the kiosk's UDP discovery response;
that discovery route remains inspection-only. Directly paired robots are the
ones eligible for owner-initiated control. AI, API and MCP agent tools stay
read-only.

Deploy the matching Vulcan app backend before commissioning this runtime.
Its current workspace registry is in memory: redeploy/restart or expiry (up to
seven days) requires re-pairing. Durable account-linked pairing is separate work.

## Switching the Pi from the desktop

1. Keep a bootable copy of the current SD card. Use the same non-root robot
   account so calibration and production/staging pairing credentials remain in
   place. Do not delete its `~/.cache/huggingface/lerobot` directory.
2. Stop the old desktop, its host/manual-drive jobs and standalone relay. Disable
   their old autostart or custom services. Run `python3 setup/setup.py --preflight`
   from this checkout. It checks the Pi platform and reports known competing
   processes before any build or installation changes. It never kills them.
3. Run a **full** install, such as `uv run setup/setup.py --build` on the
   development Pi, or `python3 setup/setup.py --tag ACTUAL_PUBLISHED_TAG` once a
   matching signed ARM64 release exists. Do not use `--ui-only` or `--update`
   for this migration. Full setup installs the pinned shared host, replaces
   the supervisor and removes the retired `/opt/sourccey-host/worker.py`.
4. Reboot into the dedicated kiosk session and run `python3 deploy/doctor.py` as
   the robot login. Check the UI, host observation-only state with actions disabled, battery, microphone, LiDAR,
   five distinct camera mappings, device access, calibration and the running host
   revision. Doctor compares the active interpreter's installed Git revision with
   the pinned runtime configuration. The dedicated
   session does not launch old desktop autostart applications.
5. In a controlled area, test local direction changes, release, timeout, UI
   termination and reboot. Then test LAN control, cloud deadlines, LAN/cloud
   exclusion and WebSocket disconnect/reconnect. A stopped session must stay
   stopped. Test an upgrade and rollback on the spare image.
6. After commissioning succeeds, remove the old desktop package/source and
   its remaining custom launchers. The kiosk does not use them. Retain the
   original image for recovery: ordinary UI rollback does not restore the old
   desktop, hardware settings or Python environment.

A physical Pi trial is still required. Passing software tests does not establish
motor timing, battery behavior, camera bandwidth or microphone quality.

## Runtime regression checks

With the packages from `deploy/robot/runtime.json` installed in the active Python
environment, run:

```sh
PYNPUT_BACKEND=dummy python -m unittest discover -s tests/runtime -v
```

These checks exercise the shared host's local loop through the real desktop
mapper at all three speeds, including rapid release/reverse transitions. The
Sourccey package's own suite tests control ownership, expiry, lock exclusion,
cleanup and real local WebSocket transport. Normal kiosk validation remains
`bun run check` and `bun run test:browser`.

To additionally test the actual Rust broker with the Python runtime and simulated
hardware, set `VULCAN_TEST_BACKEND=/absolute/path/to/vulcan-relay` for the runtime
checks above. No public service or physical devices are used by that test.

## Persistent action acceptance

Start and explicit Stop control action acceptance. The pinned runtime advertises
`persistent_actions: true`: motion watchdog expiry or connection loss stops
base/lift and holds arms while keeping the motor controller accepting input.
Fresh, authorized commands can follow; expired packets and retired connection
commands cannot resume motion. Explicit `stop_motion: true` still disarms, as do
hardware failures and service shutdown. A supervisor restart starts observations
with actions disabled, and never replays movement.

Zero wheel velocity is an ordinary motor action, not a special release message.
Stopping a lift jog targets its measured position. The action/observation cadence
remains approximately 30 Hz; port 5557 carries separate supported one-time events.

## Camera reconnection

The kiosk observation host retries cameras missing at startup and reopens a
camera after 0.5 seconds of continuous read failures. Each camera is retried in
the background using its configured USB alias. Failed attempts wait two seconds
before another try. The camera stays offline until it returns a fresh frame.
Other cameras and the current motor control state are left alone.

Reconnect each camera to its original USB port. Moving it to a different port
can change its role. A device that never appears in Linux still needs a USB
connection check.

## Which runtime setup installs

The kiosk and robot runtime have independent release tags. The kiosk installs
exact Git commits listed in `deploy/robot/runtime.json`, rather than whichever
runtime tag or PyPI version happens to be newest.

Full setup and runtime repair check the shared standard and advanced arm homing
routine on both sides against a simulated Feetech bus before enabling the new
environment. The Sourccey package owns the position homing adapter. Setup
verifies that the right shoulder range stays clear of the encoder wrap while
preserving both physical endpoints. It opens no motor ports and writes no
calibration. New standard and advanced calibrations apply this protection.
Existing saved ranges stay unchanged until the operator calibrates again.
A UI-only update preserves the installed driver. Run runtime repair to install
the driver pinned in the new release.

- `python3 setup/setup.py --build` builds this kiosk checkout, bundles its runtime
  pins, and provisions those revisions by default.
- `python3 setup/setup.py --tag vX.Y.Z` installs a signed kiosk release. Its
  packaged runtime pins select the Python revisions, even if the checkout from
  which setup was launched is newer. An older kiosk release retains older pins.
- `--ui-only`, normal UI updates, rollback, and offline restore preserve the
  installed Python runtime. Runtime repair installs the pins bundled with the
  installed kiosk release.

The package embeds `runtime_setup.py`, the pins and ARM64 dependency constraints.
Full provisioning runs that installed copy. It uses uv to create a separate
Python environment identified by a hash of the pins and constraints, installs
both repositories at their exact commits, checks dependencies, and points the
systemd host service at that interpreter. Re-running the same setup can reuse the
matching environment. Existing calibration, pairing and event profiles are kept;
startup returns to observations with motor actions disabled.

Tagging the runtime does not rewrite old kiosk releases. Update the kiosk pin and
build/publish a new kiosk release to include a new runtime in prebuilt installs.

## Visible setup and update progress

Kiosk Setup & Updates displays actual download bytes, source-build stages,
verification, installation, runtime provisioning and restart. Long builds use an
indeterminate indicator, not an invented percentage. A small activity banner
links to progress from other screens and prevents idle dimming during an update.
The screen briefly closes when the kiosk restarts, then reads the saved status.

`setup/setup.py --build` reports progress in the login session, while `--tag`
reports its verified download and full install. Build commands still run in the
terminal; the UI does not expose a shell or arbitrary build arguments. The
privileged updater publishes its own status independently. The native reader
selects the newest operation and checks the reporting process identity so an
exited build is shown as interrupted. Progress files authorize no operation.
Existing maintenance checks, signatures, rollback copies and hardware locks stay
in force. A normal UI update preserves the runtime; full setup or runtime repair
installs this release's exact pins with motor actions off.

Offline kiosk installation stages the verified package in a private APT archive
cache, using its Debian version filename. This supports APT's `--no-download`
mode for prereleases without permitting dependency downloads or relying on the
machine's shared archive cache. Failed installs retain the package-manager error
in the update screen and restore the previous UI.
