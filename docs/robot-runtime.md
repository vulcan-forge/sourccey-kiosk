# Shared robot runtime and desktop migration

`lerobot-robot-sourccey` owns the robot implementation, local drive mapping,
LAN host loop, command leases, WebSocket relay, telemetry and hardware cleanup.
Both `sourccey-host` on its own and the kiosk's supervised sessions call that
same runtime. The kiosk installs pinned revisions with uv; it does not copy or
maintain a second robot loop.

The kiosk's lightweight systemd supervisor owns session selection, confirmation,
local IPC and the hardware lock. It starts idle and imports no camera, model or
LeRobot code until a user explicitly starts a hardware job. Local mode initializes
no cameras or cloud connection. Remote mode starts cameras and the optional relay
after hardware readiness. Cloud authentication and retries run outside the motor
thread and do not delay touchscreen startup. Pairing credentials and calibration
remain under the existing robot account; the UI only exposes pairing controls.

## Control ownership and stopping

Local, remote and calibration jobs are mutually exclusive. Standalone hosts use
the same `/run/sourccey-motion.lock` as the supervisor and updater. Supervised
children validate the inherited lock rather than acquiring a competing one.
Session shutdown stops motion before closing telemetry, relay and devices.
A systemd restart returns to idle and does not restart a hardware job.

In remote mode, the first valid command claims either the existing LAN transport
or one particular cloud connection. Commands from the other source are ignored
and cannot renew its lease. LAN keeps its existing trusted-network LeRobot
protocol; it does not authenticate individual clients sharing that transport.
Run one authorized workstation on an isolated robot LAN.

The default watchdog is 500 ms. Malformed commands, heartbeats and rejected
sources cannot keep motion alive. Arm-only patches do not renew a previous
wheel/lift lease. A timeout, explicit remote stop, failed action or loss/change
of the owning cloud connection ends the host session. Reconnection alone cannot
resume motion: start a new workstation session explicitly from the kiosk.
Before the first control command, an idle relay may reconnect without claiming
hardware control. LAN and cloud status messages are not movement authorization.

Local release and expired presses still stop immediately. A delayed renewal
cannot reactivate an expired press. The desktop X/Y slew, speed levels, mixer
and motor driver remain unchanged; no additional startup ramp is enabled.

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

## Planned WebSocket channels

The agreed three-connection design uses these endpoint names:

| Channel                              | Proposed endpoint        | Corresponding LAN port |
| ------------------------------------ | ------------------------ | ---------------------- |
| Actions and control acknowledgements | `/ws/robot/actions`      | TCP 5555               |
| Observations, cameras and telemetry  | `/ws/robot/observations` | TCP 5556               |
| Events, audio and request responses  | `/ws/robot/events`       | TCP 5557               |

All three connections use WSS on the same public port, normally 443, and belong
to the same authenticated robot session. Separate connections allow independent
buffering for actions, observations and events. Discovery continues to use
pairing and HTTPS session lookup; it does not need another WebSocket port.
LAN discovery remains UDP 42111.

These endpoints are planned, not implemented. The current runtime uses one
`/ws/robot` connection for actions and observations. The event bridge and matching
cloud server routes remain implementation work. The LAN event channel is
optional and disabled by default.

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
   the robot login. Check the UI, host idle state, battery, microphone, LiDAR,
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
