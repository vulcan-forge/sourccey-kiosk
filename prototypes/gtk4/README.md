# Sourccey GTK4 touchscreen prototype

A separate Rust executable for the Pi 5, developed against kiosk b4788af.
It is outside the Tauri build and updater. No change to the installed kiosk,
session, systemd units or robot host is required. The design target is 1024 × 600.

## What works

- Home, Device, Battery and Network, with an expandable 22-item hardware list.
  Escape dismisses a panel or exits the window. The refresh button requests
  another inventory sample. The native build embeds the production logo and
  SVG paths at compile time.
- The Rust device reader and passive inventory come from the kiosk source.
  One worker samples device usage every five seconds on Home and every two
  seconds in Device, off the GTK thread. CPU sampling spans 250 ms. Status
  refreshes approximately once a second. A missing sensor has no invented value.
- The only host socket requests are fixed `status` and `audioStatus` reads.
  There is no control lease, device initialization, pairing, network mutation,
  update, or service restart. Battery percentage requires a fresh plausible
  gauge sample. A charge conflict suppresses the charging indication.

Robot, Settings and Pair robot are inactive layout placeholders. Network
shows a local interface address. A Wi-Fi editor, QA previews, pairing, update
readiness, display sleep and robot controls remain in the existing kiosk.
The footer distinguishes the prototype from an installed release.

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

For an interactive preview use a separate development desktop session.
The executable does not acquire the production UI lease and must never
replace the deployed systemd unit. Use `--offline` to skip all telemetry.

```sh
GSK_RENDERER=cairo GDK_DISABLE=gl,vulkan ./target/release/sourccey-gtk4
```

The quick ARM64 renderer trial used GTK 4.18.6, X11, a private Xvfb display
at 96 DPI and the Adwaita theme. Six-second Home means were 135.36 MiB with
automatic renderer selection, 69.45 MiB with Cairo alone and 25.24 MiB with
Cairo plus GL and Vulkan disabled. Xvfb has no direct GPU acceleration.
These numbers describe this virtual display only. Retest with the physical
display before selecting a deployment renderer.

## Pi 5 results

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
launching the prototype. Its open screen was not controlled. The prototype
does not yet include the rest of the production workload, so the difference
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
