# Sourccey GTK4 kiosk

The native Linux frontend lives alongside the Tauri/Next.js app. Both use the
same station transport, display power controls, update services, telemetry
reader and UI lease. The GTK executable embeds the brand, icon paths and
calibration illustrations at build time. It reads the kiosk version from
the root package.json. It has no browser, JavaScript server or LeRobot dependency.

Signed ARM64 releases starting with 0.0.2-rc.21 include the native UI at
`/usr/lib/sourccey-kiosk/sourccey-gtk4` alongside Tauri. The default session
still starts Tauri. GTK4 requires a compatible Trixie system with GTK 4.12+
and SVG support. Pass `--kiosk` only in the supervised kiosk session.
The optional binary is built separately for releases. A local Tauri build
does not compile GTK4.

The GTK display timeout is independent of browser storage
and lives in `$XDG_CONFIG_HOME/sourccey-kiosk/idle-seconds` (default
`~/.config/sourccey-kiosk/idle-seconds`).

## Dedicated GTK4 session

On a compatible dedicated kiosk, the optional [native user-service
profile](91-native-ui.conf) selects GTK4 with the Cairo renderer, retaining
the packaged launcher as fallback for older packages. Install it as the
kiosk user only after checking for existing overrides with
`systemctl --user cat sourccey-kiosk.service`. Save any existing profile
before replacing it.

```sh
install -Dm600 prototypes/gtk4/91-native-ui.conf \
  "$HOME/.config/systemd/user/sourccey-kiosk.service.d/91-native-ui.conf"
systemctl --user daemon-reload
```

The next kiosk launch picks up the profile. The GTK4 branch sets
`GDK_DEBUG=no-portals` for this process only. This assumes a dedicated
session with local assets and direct access to kiosk services. Omit the
flag for sandboxed sessions or features that need desktop portals, such as
a desktop file picker. D-Bus activation remains available to other clients.
Do not disable PipeWire, WirePlumber or the document and permission services.

On the test Pi with GTK 4.18.6, a private bus recorded one desktop portal
request at startup with the default settings and zero with this flag.
All 22 offline screens matched with transient scrollbar animations disabled.
In a separate idle trial, stopping only the unused desktop portal and GTK
backend reduced total process PSS by 17.9 MiB over two ten-second samples.
The savings depend on other clients leaving those services idle.

## Modes

- Default preview reads passive telemetry and calibration status. It rejects
  writes, network scans, private settings, pairing and chat traffic. Some
  screens will display a read-only error until the kiosk owns the UI.
- `--offline` skips all service reads. `--bench` and `--render` enable a
  stdin-driven preview harness. None can be combined with `--kiosk`.
- `--kiosk` is the explicit full-screen control mode. Use only in a
  supervised session on a compatible installed robot with the other UI
  stopped. It requires a private XDG runtime directory and the same
  exclusive UI lease used by Tauri. The host retains hardware ownership.
  Normal exit restores brightness. The standalone `--restore-screen`
  helper can be used for crash recovery by a session supervisor.
- `--compact` targets 800 × 480. The default is 1024 × 600. Select a route
  at startup with `--page NAME`. Ctrl+M opens Chat without changing the
  production sidebar layout.

## Screens and checks

| Routes | Behaviors |
| --- | --- |
| home | Live Device, Battery and Network header, hardware details, pairing, security and update notices |
| robot, calibrate | Start/stop, scoped Studio grants, connector capabilities, local drive, logs, guided and expert calibration |
| settings, power, network, audio | SSH password, pairing, screen timeout, Wi-Fi, Ethernet, saved profiles, hotspot, audio direction, levels and tests |
| qa, qa-cameras, qa-lidar | Pose guidance, supervised sequence and individual checks, camera and LiDAR previews |
| system, setup, developer, developer-maintenance, logs | Update and repair jobs, runtime versions, environment, observation mode, untorque and log management |
| chat | Discovery, pairing, local commands, paired agent and a read-only inspector with explicit navigation links |

The host validates epochs, scoped sessions and commands. A modal, navigation,
focus loss or display sleep interrupts held controls. Chat panels cannot
dispatch a motion command. Preserve these boundaries when adding pages.

The automated native tests include an opt-in GTK interaction test with
in-process fixtures. It walks the actual navigation, dialogs, keyboard,
password editing, simulated start, drive interruption and disarm, the chat
inspector and sleep guard. Perform a supervised
hardware acceptance pass before changing the default service. Check physical
touch, display wake, manual stop and reconnect behavior, every consent step,
calibration, camera and LiDAR streams, audio, network recovery, paired agent
traffic and signed update/restart on a test installation. The offline renders
compare layout and missing-data states. They cannot establish exact visual
or behavioral parity on their own.

## Build on Linux

Use a Linux build machine with Rust 1.100, pkg-config, GTK4 development
libraries (4.12 or newer) and SVG support in GdkPixbuf. On Debian the relevant
packages include `libgtk-4-dev` and `librsvg2-common`. Use the same checkout
layout as this directory. The optional `SOURCCEY_SOURCE` build variable points
to a separate kiosk source tree when developing outside the repo.

```sh
cd prototypes/gtk4
cargo build --locked --release
cargo test --locked
cargo clippy --release --locked -- -D warnings
```

Run the interaction test on a private X server. Export the offline pages
in a scratch directory to keep screenshots separate from live telemetry.

```sh
export GDK_BACKEND=x11 GSK_RENDERER=cairo GDK_DISABLE=gl,vulkan
export GTK_THEME=Adwaita GTK_A11Y=none
xvfb-run -a cargo test --locked -- --ignored --test-threads=1
root="$PWD"
mkdir -p target/screens
cd target/screens
xvfb-run -a python3 "$root/screens.py" "$root/target/release/sourccey-gtk4"
xvfb-run -a python3 "$root/screens.py" "$root/target/release/sourccey-gtk4" --compact
cd "$root"
```

Launch a preview on a development desktop using the same renderer variables.

```sh
./target/release/sourccey-gtk4 --page settings
```

## Pi 5 measurements after the migration

### CPU sampling on the physical Pi 5

The earlier CPU percentages below used the ratio of busy ticks to total
ticks. Treat short samples on this board with caution. The kernel uses
tick accounting for busy time and tracks idle time independently. See
[Linux CPU load accounting](https://docs.kernel.org/admin-guide/cpu-load.html).

During a 63-second check on a 4 GB Pi 5 running RC 21, the CPU frequency
sampled at 1.6 GHz throughout. In half-second windows with reported CPU
below 2%, hardware cycles averaged 3.47% of four-core capacity. In windows
reporting at least 5%, cycles averaged 3.50%. The high readings coincided
with extra system and softirq ticks. These counters do not identify a
specific USB device as the cause.

GTK4, Tauri, the host CLI and MCP share the sampler in
`robot/telemetry/device.rs`. It now subtracts idle and I/O wait time from
elapsed monotonic time across online CPUs. The 250 ms window and output
schema are unchanged. The deployed RC 21 binaries still use the earlier
calculation.

| Observation mode, 227 adjacent 250 ms samples | Mean | Range |
| --- | ---: | ---: |
| Busy tick ratio measured alongside the probe | 1.39% | 0–20.49% |
| Rust probe using elapsed time and idle counters | 3.20% | 2.1–4.1% |

A separate 2.45-second low-priority single-thread load reached 28.1%
across the board and 100% on one core. The next complete idle sample read
3.1%. This changes measurement accuracy. It does not establish a reduction
in CPU work or measure touch latency. Cameras stayed connected, motor
actions stayed disabled and audio capture and playback stayed off.

### Earlier GTK4 measurements

One pass on the same 4 GB Pi 5, with the installed service left running.
The baseline and the two steady GTK views were sampled for ten seconds each.

| UI and state | Mean PSS | Highest sample | CPU, % of one core |
| --- | ---: | ---: | ---: |
| Installed Tauri service, passive | 250.98 MiB | 251.10 MiB | 0.40% |
| GTK4 Home | 28.09 MiB | 28.12 MiB | 0.10% |
| GTK4 Device | 30.43 MiB | 30.47 MiB | 0.30% |
| GTK4 30 dashboard actions | 31.87 MiB | 33.32 MiB | 2.75% |
| GTK4 after navigation | 33.32 MiB | 33.32 MiB | 0.17% |

These readings cover the enlarged GTK app in observer mode using Cairo on
Xvfb. The installed Tauri service used its normal display and its open page
was not controlled. Neither measurement includes the robot host or display
server. A 1 GB board running real control and camera workloads still needs
a separate test.

A separate offline test visited Robot, Calibration, General, Battery Data,
Audio, Network, QA, both sensor shortcuts, System, Setup, Logs, Developer,
Chat and Home five times in the same process. End-of-cycle PSS was 35.59,
40.98, 41.03, 41.06 and 41.07 MiB. This short run omits live device work.

## GTK main loop on the Pi 5

The dashboard worker sends each snapshot through a bounded channel with
room for one waiting reading. GTK handles delivery on the main loop when
the channel wakes it. The reader keeps its original cadence and still
checks host status while the screen sleeps. SIGINT and SIGTERM dispatch
the existing stop and exit path on that same loop.

Two runs on a private Wayland display on the 4 GB Pi 5 compared the
previous timers and the new code in opposite orders. Both used the same
CPU sampler, the Cairo renderer and passive telemetry with RC 21 still
running. Each preview warmed up for two seconds on Home, then spent 18
seconds on Home and eight measured seconds on Device after one second
to settle. Values below are means of the two runs.

| Main thread | Home before | Home after | Device before | Device after |
| --- | ---: | ---: | ---: | ---: |
| Voluntary context switches/s | 10.39 | 3.06 | 11.50 | 4.44 |
| CPU time in ms/s | 1.40 | 1.08 | 4.49 | 4.47 |

Context switches come from the main thread's procfs status and CPU time
from schedstat. Process PSS differed by less than 0.1 MiB. The previews
exercise snapshot delivery. Only the controlling kiosk installed the old
100 ms shutdown timer, so its removal is outside these measurements.
All 22 offline 1024 × 600 renders matched byte for byte. Separate tests
verify that either shutdown signal exits the main loop in an isolated
child. Physical touch latency and whole-board power remain unmeasured.

## Shared dashboard readings

A completed status, audio or system read from a panel can satisfy one
dashboard read within its original sampling period. The dashboard falls back
to its bounded reader on expiry. Control checks and commands always make
their own requests. The updates page receives the shell's two-second poll.

On the 4 GB Pi 5, two read-only GTK previews ran side by side on a private
1024 × 600 Xvfb display. Each page ran for 9.6 seconds after both previews
reported ready. These counts include startup. They count connections to the
named host socket using `strace -f -e trace=connect` on the preview children.
They measure IPC traffic only.

| Page | Socket | ec279fc | Shared readings |
| --- | --- | ---: | ---: |
| Robot | control | 31 | 21 |
| Chat | control | 20 | 12 |
| Audio | audio-control | 12 | 8 |
| Home | control | 10 | 10 |
| Home | audio-control | 5 | 5 |

## X11 window manager comparison

The live Openbox process used 10.1 MiB PSS. To compare alternatives, an
isolated GTK fixture requested fullscreen on Xvfb, reported its allocated
size and active state, and received a synthetic pointer click at the center
of the Device button. All four configurations activated the window and
opened Device. PSS below is from the manager alone after the fixture closed
on the 1024 × 600 test display. Shared library accounting depends on other
running processes, including the live session.

| Manager | PSS (MiB) | 1024 × 600 | 1280 × 720 |
| --- | ---: | --- | --- |
| Openbox | 8.3 | Filled | Filled |
| Matchbox without title bar | 4.6 | Filled | Filled |
| dwm (Debian default) | 2.5 | Filled | Filled |
| None | 0 | Filled | Stayed at 1024 × 600 |

Keep Openbox in the production session for now. The launcher waits on its
PID and stops the kiosk when it exits. Removing that wait would also end
the session. Matchbox merits a physical trial with touch, keyboard focus,
app restart, screen wake and the Tauri fallback. Review window manager
shortcuts and desktop escape paths before deploying any replacement.
The fixture did not test physical touch or session recovery.

## Native Wayland trial on Pi 5

The same GTK build and running host were compared in observation mode on
a 4 GB board using the 1024 × 600 HDMI touchscreen. The test switched the
display session from LightDM, Xorg and Matchbox to labwc with a private
configuration and no desktop autostart. The compositor used the DRM and
libinput backends with the Pixman renderer. GTK used the Wayland backend
and Cairo renderer. Neither Xorg nor Xwayland ran during this trial.

| Home, 90 seconds | Xorg + Matchbox | Wayland + labwc |
| --- | ---: | ---: |
| Mean system memory used | 369.1 MiB | 349.6 MiB |
| Mean CPU across four cores | 1.82% | 1.59% |
| Display processes, snapshot PSS | 91.6 MiB | 26.8 MiB |
| Swap used | 0 MiB | 0 MiB |

RAM is total minus available. CPU excludes idle and I/O wait. Both runs
had bursts and the X session had been running longer. These short trials
do not establish a repeatable CPU improvement. Process PSS includes shared
file mappings and cannot predict the difference in whole-system RAM.

Repeated motion at an unchanged pointer position reset the GTK idle timer
during periodic dashboard refreshes on Wayland. Count only actual pointer
movement, while continuing to deliver motion to GTK. Check sleep with the
cursor stationary over Home, then verify that the first tap only wakes the
screen and that the next tap opens Device. The packaged boot path remains
unchanged.

## Physical display trial

The Pi 5 ran the ARM64 release from `ec279fc` on the 1024 × 600 HDMI
touchscreen with the packaged 0.0.2-rc.20 host in observation mode. A
temporary user-service override selected GTK4 with the X11 backend, Cairo
renderer and GL and Vulkan disabled. Removing the override and reloading
the user manager after GTK signaled readiness left the current process
running and restored Tauri for the next service start.

| View | GTK4 process PSS | Sampling |
| --- | ---: | --- |
| Home just after startup | 30.97 MiB | 5 s mean |
| Device panel | 33.28 MiB | 5 s mean |
| Home after opening Device and hardware inventory | 34.88 MiB | Single sample |

The system reported 380–383 MiB used with zero swap during GTK sampling.
The initial Tauri reading was 552 MiB used. These are short whole-system
snapshots with other workloads running. The GTK process averaged 0.17% of
one core over 12 seconds back on Home. Device displays a 250 ms sample
across the whole machine, so its percentage can differ substantially.

The window captures verified Home, Device and the expanded hardware grid.
The host omitted both shoulder lift readings in two samples and reported
conflicting battery charge data. The UI showed unknown motor states and
withheld the percentage. No physical movement, calibration, or network
configuration was exercised. This trial used a 4 GB board.

## Earlier dashboard-only prototype

The quick ARM64 renderer trial used GTK 4.18.6, X11, a private Xvfb display
at 96 DPI and the Adwaita theme. Six-second Home means were 135.36 MiB with
automatic renderer selection, 69.45 MiB with Cairo alone and 25.24 MiB with
Cairo plus GL and Vulkan disabled. Xvfb has no direct GPU acceleration.
These numbers describe this virtual display only. Retest with the physical
display before selecting a deployment renderer.

### Original Pi 5 results

On a 4 GB Pi 5 running the existing kiosk, the native ARM64 release binary
was 674,024 bytes, excluding system GTK libraries. Two fresh trials using
Cairo with GL and Vulkan disabled produced the following results.

| UI and state | Mean PSS, trial 1 / 2 | Highest sample | CPU, % of one core |
| --- | ---: | ---: | ---: |
| Installed Tauri service, single passive run | 251.11 MiB | 251.22 MiB | 0.33% |
| GTK4 Home | 25.19 / 25.21 MiB | 25.29 MiB | 0.11% |
| Device panel | 28.53 / 28.54 MiB | 28.71 MiB | 0.19% |
| 30 actions per run | 30.54 / 30.36 MiB | 32.02 MiB | 2.67% |
| Home after navigation | 32.02 / 31.74 MiB | 32.02 MiB | 0.08% |

In a separate process, four consecutive batches of 30 actions reached peaks
of 31.76, 31.77, 31.77 and 31.79 MiB. Home settled at 31.79 MiB after the
last batch. Long-term memory growth still needs a longer test.

These are process measurements from the prototype and a reference service.
An isolated Xvfb run does not exercise the physical Pi GPU or touchscreen.
The installed service ran on its normal display and was sampled before
launching the prototype. Its open screen was not controlled. That dashboard
build included a subset of the production workload, so the difference
is not a forecast of RAM available on a 1 GB board.

## Reproduce measurements

Use an unprivileged kiosk user with read access to the service processes.
Requires Python 3 and Xvfb with xauth. Run on a supervised, stationary bench.
The optional baseline samples the installed service in its current state
without navigating it. The prototype runs after that baseline. Commands below
use the private virtual display for the prototype only.

```sh
export GDK_BACKEND=x11 GTK_THEME=Adwaita GTK_A11Y=none
xvfb-run -a -s "-screen 0 1024x600x24 -dpi 96 -nolisten tcp" \
  python3 bench.py ./target/release/sourccey-gtk4 --baseline --seconds 18 --modes cairo cairo
xvfb-run -a -s "-screen 0 1024x600x24 -dpi 96 -nolisten tcp" \
  python3 bench.py ./target/release/sourccey-gtk4 --quick --seconds 6 --modes default cairo-only cairo
```

Use `--export` instead of `--baseline` with a single mode to save four
rendered widget PNGs in the working directory. Images can include the local
IP and live device readings. No desktop or external window is captured.
`--bench` and `--render` are stdin-driven harness modes used by bench.py.

Each run warms up for 2 s. The script samples proportional memory from
`smaps_rollup` about once per second. CPU equals the change in user plus
kernel clock ticks divided by elapsed wall time and clock frequency.
100% means one core. Home and Device each run for 18 s, followed by 30
scripted UI actions over 12 s and a 6 s recovery sample after a 2 s pause.
Actions include scroll requests, which can be no-ops when all data fits.
Sampling can miss short peaks. CPU results near zero are quantized.

The installed baseline includes the app and its WebKit children. The
prototype samples its one UI process. Neither includes the display server,
independent host, benchmark driver or other system services. The installed
app stays up and can share library pages with the prototype. Different
display backends, features and workloads preclude a whole-system savings
claim. Verify physical touch, GPU behavior, camera load, sustained memory
pressure and controller timing on the actual target before migration.
