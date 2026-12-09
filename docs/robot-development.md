# Develop on an installed robot

Keep the signed kiosk release installed. From a compatible checkout on the
robot, as the kiosk login account:

```sh
bun install --frozen-lockfile
bun run robot:dev:start
bun run robot:dev:status
bun run robot:dev:stop
```

These commands manage the touchscreen UI only. They never start, restart,
upgrade, disarm or enable `sourccey-host`. The installed LeRobot/Sourccey host
remains the only action listener, camera owner, observation publisher and relay.
Opening the dev UI sends status requests, not action-enable requests. An existing
LAN/cloud control session continues. If touchscreen driving loses its UI during
handover or reload, normal input expiry/release applies; a new UI never inherits
a touchscreen drive token or replays movement.

An already-running dev session makes another `start` a no-op. A different
checkout cannot start another dev session. Native UI processes also hold an
exclusive per-user UI lock, separate from the hardware lock. Starting actions
from either version still goes through the installed supervisor and its single
observation host; it cannot create a second motor/camera loop.

The installed UI stays visible while Tauri compiles. Dev mode temporarily masks
its user service so an update or automatic restart cannot open a second UI.
Once the compiled app has rechecked the installed protocol/runtime, it stops
only the tagged UI and takes the display. Source/frontend edits hot reload;
Rust changes require stop/start. Raw Tauri dev commands on an installed robot
are rejected with directions to this managed workflow.

Stopping dev mode, compilation failure, or dev-service/process failure restores
the tagged UI through systemd's `ExecStopPost`. The host keeps its existing action
state and ownership. This is UI rollback, not a backend upgrade or rollback.
Readiness and backlight state use a separate dev runtime directory, so a dev
window cannot acknowledge a tagged update as loaded. Dev update/install/repair
buttons are disabled and their native commands are rejected. Exit dev mode to
perform maintenance through the installed app or setup script.

The UI shows **Dev preview**. Status reports the checkout/commit, whether its page
loaded, and the installed host PID/runtime/action owner. Logs are in
`.local/dev/ui.log` and the user journal:

```sh
journalctl --user -u sourccey-kiosk-dev.service --no-pager
```

## Prerequisites and SSH

Use the same login account as the graphical robot session, with Node 24, the
checkout's exact Bun version and Rust 1.100.0. Put tools on PATH or in the ignored
`.local/dev-tools/bin/` directory; the launcher prepends that directory. It uses
one Cargo job and lower process priority. The first native compile can take
minutes and still shares CPU, RAM and storage with the host. Measure control
latency under build load before relying on this during demanding robot work.
The launcher fails before takeover if the host protocol or Sourccey revision
differs, another preview uses port 1420, or the installed UI was already masked.
It never changes runtime pins to make a mismatch disappear.

For an SSH shell, select the existing display and its authorization file first
(these are the default kiosk account's X11 paths):

```sh
export DISPLAY=:0
export XAUTHORITY="$HOME/.Xauthority"
export PATH="$PWD/.local/dev-tools/bin:$HOME/.cargo/bin:$PATH"
bun run robot:dev:start
```

The aliases call the same standalone Python entry point. If Bun is not on the
SSH shell's PATH, `python3 scripts/robot_dev.py start` (or `stop` / `status`)
still locates the tools in `.local/dev-tools/bin` and the standard user Rust
installation.

Rebooting returns to the installed release. The runtime service mask and dev
unit are temporary. If systemd cannot restore the installed UI, inspect the
dev-unit journal; do not start a second robot host. For manual display recovery
after stopping the dev unit:

```sh
systemctl --user unmask --runtime sourccey-kiosk.service
systemctl --user start sourccey-kiosk.service
```

Development is a live client of the real robot, not a hardware sandbox. Motor
commands, pairing and network changes are real. Backend development requires
an explicit, separately commissioned runtime switch with the current host
stopped; the UI preview deliberately does not do that.
