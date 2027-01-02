<p align="center">
  <a href="https://vulcanrobotics.ai/"><img src="kiosk/assets/logo.png" width="80" alt="Sourccey"></a>
</p>

<h1 align="center">Sourccey Kiosk</h1>

<p align="center">
  Meet Sourccey. Your friendly developer robot.<br>
  <strong>Sourccey is the #1 robot for developers!</strong>
</p>

<p align="center">
  Give your AI agent access to robot health metrics over MCP.<br>
  Calibrate the arms, check hardware, and take full control of the robot from the touchscreen.
</p>

<p align="center">
  <a href="https://vulcanrobotics.ai/store?buy=sourccey"><strong>Buy Sourccey</strong></a> &nbsp;·&nbsp;
  <a href="#connect-an-agent">Connect an agent</a> &nbsp;·&nbsp;
  <a href="#preview-the-touchscreen">Preview the UI</a> &nbsp;·&nbsp;
  <a href="docs/pi-install.md">Install on a Pi</a> &nbsp;·&nbsp;
  <a href="https://github.com/vulcan-forge/sourccey-kiosk/releases/latest">Latest release</a>
</p>

<p align="center">
  <a href="docs/screenshots/qa.png"><img src="docs/screenshots/qa.png" width="760" alt="Sourccey’s Robot QA screen showing the starting pose, arm alignment instructions and individual tests"></a>
</p>

## Connect an agent

### Set up Sourccey Kiosk with your AI agent

1. Power on your robot and make sure you can reach its Raspberry Pi over SSH.
2. **Copy the prompt below** into an AI agent with terminal access. Replace `robot-host` with your SSH alias or `user@hostname`.
3. Review the agent’s plan before approving installation. Keep passwords and private keys out of chat.

```text
Set up Sourccey Kiosk on my robot over SSH at robot-host.
Use https://github.com/vulcan-forge/sourccey-kiosk and read docs/pi-install.md.

If the kiosk is installed, use it without reinstalling. For a fresh Pi,
clone the repo on the Pi and run python3 setup/setup.py --preflight
from the repo root. Confirm the robot is idle and show me the plan
before I approve installing the latest signed release with --latest-stable.
Preserve pairing and calibration. Do not enable motion.

Follow docs/performance.md to connect this agent to the read-only MCP server.
Call get_device_stats and show me CPU usage, RAM usage and temperature.
```

> [!TIP]
> **Already running Sourccey Kiosk?** Use the same prompt. Your agent can connect to the installed kiosk without reinstalling it.

### Try your first health check

If a camera preview feels slow, ask your agent to compare the Pi’s workload.

> Take five device snapshots while the preview is open. Wait for me to close it, then take five more. Compare CPU usage, RAM usage and temperature. Flag missing readings and tell me what to measure next.

### Configure MCP manually

On a provisioned robot, the built-in **Model Context Protocol (MCP)** server exposes one read-only tool, `get_device_stats`. Call it with `{}` for a fresh snapshot. It runs over standard input and output without opening a network port, requesting motor control or requiring `sudo`.

From your workstation, replace `robot-host` with a trusted SSH alias that supports noninteractive login. Check the connection with a single JSON snapshot.

```sh
ssh -T -o BatchMode=yes -o StrictHostKeyChecking=yes robot-host \
  /opt/sourccey-host/sourccey-host --device-stats
```

<details>
<summary><strong>Copy the MCP configuration for your agent</strong></summary>

Use this in clients that accept an `mcpServers` map. Replace `robot-host` with the same SSH alias.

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

For a client running directly on the Pi, use `/opt/sourccey-host/sourccey-host` as the command and `["--device-stats-mcp"]` as its arguments.

</details>

The touchscreen and agent share the same [device stats reader](robot/telemetry/device.rs). Readings cover the whole Pi. Memory and storage use bytes, CPU usage is a percentage, and missing readings are `null`. See the [field reference and measurement guide](docs/performance.md) for per-core usage, clock speed, fan speed and service-level measurements.

| Hardware connections | Device performance |
| --- | --- |
| [![Home dashboard with 22 connected devices and individual motor indicators](docs/screenshots/hardware.png)](docs/screenshots/hardware.png) | [![Device panel with temperature, cooling fan, per-core CPU usage, RAM, swap and storage](docs/screenshots/device.png)](docs/screenshots/device.png) |
| Expand **Hardware connections** to check each motor and camera. | Tap **Device** to compare current usage with capacity. |

*Screenshots from v0.0.2 on a Raspberry Pi 5. Controls are disabled in read-only previews. The preview ran without network access to keep the robot’s address private.*

## Preview the touchscreen

You can work on the Rust and GTK4 interface without a robot. On Linux, install Rust 1.100.0, a C toolchain, `pkg-config`, GTK 4.8+ development headers and `librsvg2-common`. Open a terminal in a graphical session.

```sh
git clone https://github.com/vulcan-forge/sourccey-kiosk.git
cd sourccey-kiosk
cargo run --locked --manifest-path kiosk/Cargo.toml -- --offline
```

The preview works on Wayland or X11. It leaves hardware readings empty. For live data on a robot, follow the [managed UI development guide](docs/robot-development.md).

## Install on a Raspberry Pi 5

Start with [Pi setup](docs/pi-install.md) on **64-bit Raspberry Pi OS Bookworm or Trixie**. From a trusted checkout, run `python3 setup/setup.py --preflight` to check for competing services before installation.

- Follow the [signed installation steps](docs/pi-install.md#customer-and-factory-installs) with `--latest-stable` or pin a release with `--tag`.
- Use the [supervised bench guide](docs/first-robot-trial.md) before enabling motion, calibrating or running QA.
- The [signed ARM64 package](docs/releases-and-updates.md) includes the UI and robot host. The updater checks startup and keeps the previous signed build for rollback.

## Find the right code

| Area | Start here |
| --- | --- |
| Touchscreen pages, controls or styling | [GTK4 kiosk](kiosk/) and [render checks](kiosk/README.md) |
| Calibration, factory QA or motion sequencing | [Robot host](robot/) and [maintenance routines](robot/maintenance/) |
| Feetech motors, cameras, sensors or the universal robot connector | [Vulcan SDK](https://github.com/vulcan-forge/vulcan-sdk) and [pinned Rust crates](robot/Cargo.toml) |
| Agent telemetry | [MCP tool](robot/device_mcp.rs) and [device stats](robot/telemetry/device.rs) |
| Provisioning, updates or recovery | [Setup](setup/setup.py) and [updater](deploy/updater.py) |

The systemd-managed Rust service `sourccey-host` owns the hardware. It starts with motion disabled. The touchscreen talks to it over a private Unix socket. Vulcan Studio uses separate observation and control channels. To inspect the field names and order on the Pi, run `/opt/sourccey-host/sourccey-host --schema`.

## Contribute

Read [AGENTS.md](AGENTS.md) before editing. Keep both Cargo lockfiles, run the [relevant checks](kiosk/README.md) and include a regression test for behavior changes. Keep powered hardware tests separate from CI.

[Report a bug](https://github.com/vulcan-forge/sourccey-kiosk/issues/new) with the kiosk version, steps to reproduce, expected behavior and what happened. Remove credentials, pairing codes and private network details from logs and screenshots.
