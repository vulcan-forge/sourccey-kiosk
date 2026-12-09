# Startup performance

The goal is a short, predictable **power-on to usable robot** time on Raspberry
Pi 5. A fast first screen and usable hardware are separate milestones.

## Foundation measurements

`bun run check:performance` reads the exported home document and counts the
scripts and styles it references. Scripts are counted conservatively, including
any legacy `nomodule` script. Gzip sizes are useful for comparing revisions;
raw size also matters for locally served assets and JavaScript parse work.

The first passing production build (Next.js 16.5.1, Webpack) measured:

| Initial resource |       Raw |      Gzip |
| ---------------- | --------: | --------: |
| JavaScript       | 552.8 KiB | 171.6 KiB |
| CSS              |  11.0 KiB |   3.2 KiB |
| HTML             |  17.5 KiB |   4.0 KiB |

These are the original baseline, not a boot-time claim. Home content works
without JavaScript; the software-update panel is a small interactive island.
The framework emits bootstrap and hydration code. No unsupported changes are
made to Next.js's generated scripts. Current sizes are reported by the budget
checker as the application changes.

Playwright saves browser paint entries and screenshots as test attachments.
These timings describe this development machine's browser and static preview;
they do not establish WebKitGTK or Raspberry Pi performance.

## Measure on the robot

Record a physical power-on timestamp and collect:

1. Kernel/userspace start.
2. Robot service process start.
3. Command endpoint and required motor hardware ready.
4. Graphical session and Tauri process start.
5. First visible screen and responsive controls.
6. First usable frame for each required camera.
7. Optional policy readiness, separately from manual control.

Use monotonic timestamps for application spans and correlate them with the boot
journal. Start with `systemd-analyze time`, `systemd-analyze critical-chain`, and
`journalctl -b -o short-monotonic`. Raspberry Pi's
[rpi-analyse-boot](https://github.com/raspberrypi/rpi-analyse-boot) can collect OS
boot diagnostics. System service activation alone does not prove hardware
readiness. Record actual display/power timing separately where firmware time is
not available in the OS report.

Repeat cold boots on the production image and report the distribution, not the
best run. Include offline Wi-Fi, disconnected Ethernet, a missing camera, and a
slow or unavailable runtime. Record Pi RAM, storage, OS/WebKitGTK versions,
display configuration, cooling, and power supply so comparisons are meaningful.

## Preserve as features are added

- Render the shell before connecting to the runtime; use capability readiness
  to enable only operations whose hardware and checks are ready.
- Keep camera acquisition/encoding and model loading outside the UI startup
  path. A runtime reconnection must not restart the page.
- Subscribe once to bounded telemetry instead of polling every component.
- Load camera previews and diagnostics only when needed. Do not send camera
  frames through React state or base64 JSON by default.
- Keep dependencies local and pinned. Install/update outside the normal boot
  path. Measure required device waits instead of adding fixed startup sleeps.
- Measure before replacing Python hardware code or the current display session.

Any budget increase should explain the user-facing feature, raw/gzip cost, and
measured effect on the Pi. Asset budgets cannot detect every CPU, GPU, or memory
regression, so test the native release on the target hardware too.

## Encoding isolation regression

The shared Sourccey host now performs JPEG encoding and observation serialization
in two independent workers with bounded, replaceable pending snapshots. A stalled
JPEG encoder can leave video unavailable while fresh motor/control state continues
to publish. Tests deliberately block each worker while checking host steering,
release, expired-press rejection and remote watchdog stops. Frame ages remain tied
to raw-frame receipt time, and stale/oversized video is omitted.

These are concurrency regression checks on simulated hardware, not Pi latency
measurements. The control cadence stays at 30 Hz and serial reads/camera snapshot
retrieval remain on the hardware thread. On the Pi, compare command-to-motor-write
and release-to-stop distributions with all five cameras active before claiming a
latency improvement. Keep CPU, memory and video freshness in that comparison.

## Command wakeup regression

The host now uses interruptible Unix/ZMQ polling for input and the earliest
active control deadline. A bounded cloud notification also wakes it on commands
or connection changes. Periodic mapper and observation schedules remain
independent of extra wakeups. Real socket tests slow observations to 1 Hz and
verify that kiosk/LAN/cloud commands, release, disconnect and expiry are handled
before another observation read. Separate regressions compare the desktop mapper
at irregular input times and ensure an expired lease after a slow write does not
wait for the next periodic tick. These checks do not establish physical response
times; serial/device work remains on the host owner thread.

## Idle display budget

The idle cover adds approximately 1 KiB gzip of initial JavaScript. It uses one
inactivity timeout, throttles pointer-move activity, and contacts the native
brightness controller only when dimming or waking. It adds no startup service
probe or root provider. The first screen remains static/local, and existing
startup budgets are retained. Backlight power savings depend on the display;
measure them on the Pi rather than infer total savings from a 5% brightness
setting.
