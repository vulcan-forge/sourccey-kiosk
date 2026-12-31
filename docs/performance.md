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

## Measure on the robot

Run `python3 scripts/measure_pi.py --seconds 60` to sample service cgroups.
Record CPU, proportional memory, available system RAM and temperature alongside
the display backend, camera subscriptions, host mode and number of active clients.
Compare the same workload with the screen awake and covered. For the development
binary use `python3 kiosk/bench.py kiosk/target/release/sourccey-gtk4 --quick`
on a test machine with Xvfb.

Measure boot to first frame, touch response and first live hardware readings
separately. Use `systemd-analyze critical-chain` and
`journalctl -b -o short-monotonic`. Repeat cold boots with missing hardware
and offline networking. Verify wake input is consumed and backlight recovery
works after a restart. Check physical brightness and power at the display.

For historical browser measurements and the side-by-side prototype, see the
version of this document at tag `v0.0.2-rc.22`.
