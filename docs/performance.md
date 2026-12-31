# Startup performance

The goal is a short, predictable **power-on to usable robot** time on Raspberry
Pi 5. A fast first screen and usable hardware are separate milestones.

## Device stats on the Pi

The **Device** button to the left of Battery shows CPU usage, RAM usage
and temperature on every page. Tap it or the Home **Device stats** tile for
the full panel. The navbar samples every five seconds while awake. Opening
the panel speeds up the same poll to two seconds. Both pause with the screen.
The reader runs outside the robot control loop and works without the network
or robot service.

### Read-only MCP tool

Start `/opt/sourccey-host/sourccey-host --device-stats-mcp` as an MCP stdio
server on the Pi. It exposes only `get_device_stats` with no arguments.
Each call returns a fresh snapshot in structured content and as JSON text.
There is no control socket access, listening port, sudo or persistent daemon.

For a workstation client with noninteractive SSH access, replace
`robot-host` with a trusted SSH alias or `user@host`. Use a configuration
like this in clients that accept an `mcpServers` map.

```json
{
  "mcpServers": {
    "sourccey": {
      "command": "ssh",
      "args": [
        "-T",
        "-o", "BatchMode=yes",
        "-o", "StrictHostKeyChecking=yes",
        "robot-host",
        "/opt/sourccey-host/sourccey-host",
        "--device-stats-mcp"
      ]
    }
  }
}
```

### One-shot JSON for scripts

For a single JSON snapshot over an existing SSH session, run
`/opt/sourccey-host/sourccey-host --device-stats`. The command exits before
service initialization and requires no sudo or control lease. Agents can use
this function from a workstation with SSH access to the Pi.

```python
import json
import subprocess


def device_stats(host):
    result = subprocess.check_output(
        ["ssh", "-o", "BatchMode=yes", "--", host,
         "/opt/sourccey-host/sourccey-host --device-stats"],
        timeout=8,
    )
    return json.loads(result)
```

Schema version 1 includes a Unix timestamp in milliseconds (`timestamp_ms`)
and the CPU measurement interval (`sample_ms`, normally 250 ms). Missing
readings are null. A zero fan speed is a valid reading.

- `cpu.percent` and each entry of `cpu.cores` report busy time on a 0–100%
  scale, excluding idle and I/O wait. `frequency_mhz` and `max_mhz` use the
  Pi's shared CPU frequency policy. `load_average` covers 1, 5 and 15 minutes.
- `ram`, `swap` and root `storage` report `used_bytes` and `total_bytes`.
  RAM usage excludes available memory, including reclaimable cache. A zero
  swap total means swap is disabled. Storage also reports `available_bytes`
  for unprivileged processes, excluding reserved space.
- `thermal` reports `temperature_celsius`, the kernel's `critical_celsius`
  trip point when available, and `fan_speed_rpm`. The critical trip point
  is distinct from the temperature where throttling starts.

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
- Measure native control jitter, stop latency and sensor age on the target Pi.

Any budget increase should explain the user-facing feature, raw/gzip cost, and
measured effect on the Pi. Asset budgets cannot detect every CPU, GPU, or memory
regression, so test the native release on the target hardware too.

## Touchscreen profile and regression checks

The Linux release uses the [WebKitGTK document viewer cache model](https://webkitgtk.org/reference/webkit2gtk/stable/enum.CacheModel.html)
and disables retained back/forward pages, WebGL, Web Audio and HTML media.
The kiosk uses native audio and JPEG previews. Revisit these settings before
adding browser video, browser audio or 3D views. Debug builds default to stock.

Set `SOURCCEY_WEBKIT_PROFILE` in the touchscreen process before launch.
Use `lean` (release default), `software` (lower memory on the tested Pi X11
stack) or `stock` (Wry defaults). Software keeps all lean settings and sets
`WEBKIT_DISABLE_DMABUF_RENDERER=1` before GTK initializes. An existing
renderer override takes precedence. Leave that variable unset for comparisons.
This flag is WebKit version and display backend dependent. Avoid changing
acceleration after navigation starts. Doing so produced a blank test window
even though DOM events and JavaScript continued to work.

For the systemd user service on a stationary bench, a temporary drop-in under
`$XDG_RUNTIME_DIR/systemd/user/sourccey-kiosk.service.d/` with a `[Service]`
section and `Environment=SOURCCEY_WEBKIT_PROFILE=software` selects software
rendering after a user daemon reload and UI restart. Remove only that drop-in,
reload and restart the UI to return to the release default. Leave the robot
service running. Finish maintenance and disarm before restarting the UI.

Use the sampler below for each profile after a fresh UI launch. Compare home,
repeated navigation through local settings, QA previews, and screen sleep/wake
separately. Repeat in reverse order. Record navigation latency as well as memory
because disabling resource caching can make repeat loads slower. Compare builds
separately to measure frontend changes. Use the same frontend for every profile.

### WebKitGTK renderer comparison on Pi 5

Four fresh offscreen GTK runs on X11, WebKitGTK 2.54.3 at 1024 × 600 in
lean, software, software, lean order. The fixture loaded the same static home
export from RAM with local asset paths. These are two-run means of proportional
set size (PSS) snapshots, including the Python GTK harness and both WebKit
children. The installed Tauri kiosk kept running and shared library pages
with the fixture. These numbers cannot predict whole-device savings directly.

| Test stage | Lean | Software |
| --- | ---: | ---: |
| Home, renderer alone | 104.4 MiB | 65.8 MiB |
| Home, all fixture processes | 191.3 MiB | 153.8 MiB |
| Device dialog open | 194.7 MiB | 157.4 MiB |
| After 20 dialog toggles | 199.9 MiB | 162.6 MiB |
| After JPEG and scroll test | 206.6 MiB | 168.0 MiB |
| JPEG and scroll CPU time | 1.35 s | 1.94 s |

Every run painted content, completed all toggles and decoded 30 synthetic
640 × 360 JPEGs during three seconds of scrolling. The 95th percentile
animation callback interval was 22–25 ms on lean and 22 ms on software.
The preview workload used about 44% more CPU time on software. Keep lean as
the default pending physical touch, live camera cadence, sustained thermals
and sleep/wake checks. The fixture excludes Tauri IPC and real devices.

### Development measurements against b4fa79f

Four fresh contexts per production build in Playwright WebKit 27.2 on Windows,
1024 x 600, home page at network idle, hardware panel closed. Count unique
successful response bodies by URL and all elements via
`document.querySelectorAll("*").length` before opening any panels.

| Measurement                         | Previous | Current |
| ----------------------------------- | -------: | ------: |
| Home page HTML bytes                |   26,208 |  12,495 |
| JavaScript response bytes           |  511,472 | 489,921 |
| All initial response bytes          |  606,808 | 571,544 |
| Home elements                       |  252-254 |   96-97 |
| Hardware buttons mounted at startup |       22 |       0 |

The framework budget includes legacy scripts WebKit skips. The home document
budget is now 16 KiB. No meaningful browser-process memory saving was evident
on Windows. This preview does not run the Linux profile or measure Pi RAM.

- A full 150-return LiDAR preview uses 8 SVG children, down from 157. The
  changing points occupy one path. QA heartbeat frequency stays the same.
- The native bridge retains one full status for display comparisons. In a
  12-joint fixture, 100 identical polls used 2,103 JSON response bytes in place
  of 59,800. This excludes request bytes, IPC framing and the host socket.
  Every poll still reads the host. Age thresholds, changed grants, errors,
  epochs and pairing prompts still reach the display. A failed read clears
  the JS revision. New display fields that use precise sample ages must also
  update `station/display.rs` and `displayField` in `station.tsx`.
- Setup and the global notice now share one update check. Update and Audio
  settings polling sleep with the screen and resume on wake. Battery and
  control status continue to refresh.

Reproduce from the checkout with dependencies installed. Run browser suites
sequentially because both use port 1421. The native command needs the Linux
Tauri build dependencies.

```sh
bun run build
bun run check:performance
bunx playwright install webkit
bun run test:webkit
bun run test:browser
cargo test --locked --manifest-path src-tauri/Cargo.toml stable_status_body_budget -- --nocapture
```

## Memory target and how to validate it

Start with a 2 GB Raspberry Pi 5 for the installed touchscreen and native
service. Treat this as a development target pending load tests. A rough
planning allowance is 300-550 MiB for the OS, desktop and display, 150-400
MiB for Tauri and WebKit, and 30-150 MiB for the host, buffers and devices.
These are budget assumptions. No hardware RSS or power measurements went
into them. A 1 GB board is experimental. Keep 4 GB available for development
and use a build machine for compilation. Studio, datasets and inference
belong on the workstation.

Run this from the checkout under the kiosk login. No robot commands are sent.
The sampler runs on demand and exits. It reads [Linux cgroup v2 counters](https://docs.kernel.org/admin-guide/cgroup-v2.html)
for each active service and [system memory counters](https://docs.kernel.org/filesystems/proc.html).
It requires cgroup v2 and CPU accounting. With `--pss`, the sampler also
reads each process's `smaps_rollup` and groups proportional memory by app,
WebKit renderer and network process. This runs automatically on Pi kernels
without the memory controller. In that case cgroup memory and OOM counts
are unavailable. Compare PSS with PSS across runs, separately from cgroup
charges. A missing service, restart, `pss_error`, or fewer `pss_samples` than
`samples` makes the corresponding comparison incomplete.

```sh
python3 scripts/measure_pi.py --seconds 120 --pss
```

Repeat for each condition with the same OS, display, power supply and USB
devices before and after changing the build. Keep drive power isolated for
passive tests.

- Home screen with the display active, then asleep.
- Studio connected to all five cameras with LiDAR active. Disconnect,
  wait for the idle buffers to drain and reconnect.
- Camera and LiDAR QA pages. Check live frame cadence and sensor freshness.
- On a supervised test rig, follow the [bench procedure](../robot/README.md).
  Check actual motor-write jitter, command expiry, disconnect and stop latency.
  Include a congested network and a client that stops reading.

Use minimum system available memory to judge headroom. Each unit's sampled
mean and maximum include its descendants and charged file cache. The sampler
also reports peaks for anonymous memory, file cache and shared memory when
available. Linux counts shared memory within the file figure. Compare each
column separately. Peaks can occur at different times. Never add them to system memory use. One-second samples can
miss short peaks. For a smaller board I would require at least 25% available
through the worst workload, no new swap traffic, zero OOM kills and no
regressions in frame freshness, control latency or watchdogs during a longer
soak. These are proposed acceptance criteria. Compare watts with an external
meter under matched workloads. CPU time and wake counts alone cannot show a
power saving.

## Native performance changes from b88edb8

- The controller waits for a local event counter, ZeroMQ input or the earliest
  deadline. The event counter signals kiosk requests, new relay commands and
  disconnects. Feedback stays at a 50 Hz target while armed and 5 Hz otherwise.
  Observation targets remain 33 ms and 66 ms. A virtual-clock test over 66 s
  schedules 5,200 armed and 1,320 disarmed waits without input, compared with
  66,000 and 13,200 fixed sleeps. Actual wake rates depend on traffic and OS timing.
- A typed status snapshot replaces JSON on the hardware thread. The publisher
  prepares the public status on changes, keeps request IDs private and forwards
  compact kiosk samples directly to the socket worker. The local test counts
  allocator calls for the handoff and touchscreen renewals only.
- Cameras reuse uniquely owned JPEG buffers. A reader holding a previous frame
  gets stable bytes. Five V4L2 devices request ten mapped buffers rather than
  fifteen. The driver determines actual counts and lengths. Verify no additional
  dropped frames on target hardware. Camera rate and resolution are unchanged.
- Each retained scan point uses 8 bytes. On the 64-bit test machine the previous
  four JSON values occupied 128 bytes per point before allocator overhead.
  The publisher reuses one serialized scan across subsequent video frames.
  Disconnected operation skips scan expansion. QA can still request the tree.
- Three relay channels start with 12 KiB of read capacity combined, down from
  384 KiB. Message limits stay unchanged. The writer receives the existing
  packet and uses its telemetry bytes. Full queues skip preparation. The host
  drops idle packet capacity after two seconds without writable peers.
- System inventory no longer launches Python and hostname for every poll.
  Background inventory, logs and audio polling pause on display sleep. Control
  status, maintenance heartbeats and stale-reading thresholds stay active.

### Development benchmarks

All timings below are Windows release microbenchmarks. Results depend on load.
Reproduce from `robot/` without attaching hardware.

```sh
cargo test --release --locked --test control_budget -- --nocapture
cargo test --release --locked --lib lidar_packet_benchmark -- --ignored --nocapture
cargo test --release --locked --features relay --lib relay_frame_preparation_benchmark -- --ignored --nocapture
```

A representative 10,000-iteration status handoff took 117 ns per operation
versus 2,813 ns to construct the prior JSON status. Allocation calls fell from
380,000 to zero in that loop. The previous 42,960,000 bytes were cumulative
requests across the run. They do not represent resident RAM. The publisher
still creates JSON. With a synthetic 256 KiB JPEG and 360 scan points, relay
preparation measured 17.9 to 0.6 microseconds at the median and 96.0 to 18.5
at p95 across three warm runs. This excludes encoding the original packet,
transport, TLS and devices. The LiDAR test compares repeated packet encoding
after a sensor refresh, with identical serialized content. A release run with
720 synthetic points and no video took 49.394 microseconds per packet for
the JSON tree and 0.348 microseconds with the prepared scan over 1,000
iterations. This excludes preparing the first scan, USB, IPC and transport.

## Idle display budget

The idle cover adds approximately 1 KiB gzip of initial JavaScript. It uses one
inactivity timeout, throttles pointer-move activity, and contacts the native
brightness controller only when dimming or waking. It adds no startup service
probe or root provider. The first screen remains static/local, and existing
startup budgets are retained. Backlight power savings depend on the display;
measure them on the Pi rather than infer total savings from a 3% brightness
setting.
