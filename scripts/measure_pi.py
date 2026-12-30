"""Read-only, on-demand Pi memory and CPU sampling. No robot I/O or daemons."""

import argparse
import json
import time
from pathlib import Path

MIB = 1024 * 1024
UNITS = ("sourccey-host.service", "sourccey-kiosk.service")


def counters(path):
    result = {}
    for line in path.read_text().splitlines():
        fields = line.split()
        if len(fields) >= 2 and fields[1].isdigit():
            result[fields[0].rstrip(":")] = int(fields[1])
    return result


def discover(root):
    # The kiosk runs in the user's service tree. Include its WebKit children
    # through the enclosing cgroup instead of adding shared pages once per PID.
    groups = {}
    for unit in UNITS:
        for path in root.rglob(unit):
            try:
                if (path / "memory.current").is_file() and counters(
                    path / "cgroup.events"
                ).get("populated"):
                    groups[str(path.relative_to(root))] = path
            except OSError:
                continue
    return groups


def read_group(folder):
    return (
        int((folder / "memory.current").read_text()),
        counters(folder / "cpu.stat")["usage_usec"],
        counters(folder / "memory.events").get("oom_kill", 0),
    )


def measure(
    seconds,
    proc=Path("/proc"),
    root=Path("/sys/fs/cgroup"),
    clock=time.monotonic,
    sleep=time.sleep,
):
    if not (root / "cgroup.controllers").exists():
        raise RuntimeError("Linux cgroup v2 is required")
    groups = discover(root)
    result = {name: {} for name in groups}
    initial = {}
    start = clock()
    before = counters(proc / "vmstat")
    lowest = float("inf")
    max_swap = 0
    samples = 0
    while True:
        mem = counters(proc / "meminfo")
        lowest = min(lowest, mem["MemAvailable"])
        max_swap = max(max_swap, mem["SwapTotal"] - mem["SwapFree"])
        samples += 1
        for name, folder in groups.items():
            summary = result[name]
            if "error" in summary:
                continue
            try:
                used, cpu, oom = read_group(folder)
                identity = folder.stat().st_ino
                first_cpu, first_oom, first_id = initial.setdefault(
                    name, (cpu, oom, identity)
                )
                if identity != first_id or cpu < first_cpu or oom < first_oom:
                    raise RuntimeError("Service restarted. Repeat measurement.")
                summary["max_sampled_mib"] = max(
                    summary.get("max_sampled_mib", 0), round(used / MIB, 2)
                )
                summary["sum_bytes"] = summary.get("sum_bytes", 0) + used
                # Inspect anonymous memory separately from file cache. The
                # kernel includes shmem in file, so never add these peaks.
                try:
                    stats = counters(folder / "memory.stat")
                except OSError:
                    stats = {}
                    summary["memory_breakdown_incomplete"] = True
                for key in ("anon", "file", "shmem"):
                    if key in stats:
                        field = f"max_sampled_{key}_mib"
                        summary[field] = max(
                            summary.get(field, 0), round(stats[key] / MIB, 2)
                        )
                summary["oom_kills"] = oom - first_oom
                summary["cpu_seconds"] = (cpu - first_cpu) / 1e6
            except (OSError, ValueError, KeyError, RuntimeError) as exc:
                summary.pop("sum_bytes", None)
                summary.pop("cpu_seconds", None)
                summary["error"] = str(exc)
        elapsed = clock() - start
        if elapsed >= seconds:
            break
        sleep(min(1, seconds - elapsed))
    after = counters(proc / "vmstat")
    for summary in result.values():
        if "error" not in summary:
            summary["mean_sampled_mib"] = round(summary.pop("sum_bytes") / samples / MIB, 2)
            summary["mean_cpu_pct_one_core"] = round(
                100 * summary.pop("cpu_seconds") / elapsed, 2
            )
    return {
        "seconds": round(elapsed, 2),
        "samples": samples,
        "total_mib": round(mem["MemTotal"] / 1024, 1),
        "min_available_mib": round(lowest / 1024, 1),
        "max_swap_used_mib": round(max_swap / 1024, 1),
        "swap_in_pages": after["pswpin"] - before["pswpin"],
        "swap_out_pages": after["pswpout"] - before["pswpout"],
        "units_missing_at_start": [
            u for u in UNITS if not any(path.name == u for path in groups.values())
        ],
        "service_groups": result,
    }


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--seconds", type=int, default=60)
    args = cli.parse_args()
    if not 1 <= args.seconds <= 86400:
        cli.error("Use 1 to 86400 seconds")
    try:
        print(json.dumps(measure(args.seconds), indent=2))
    except (OSError, KeyError, RuntimeError) as error:
        raise SystemExit(f"Cannot read Pi counters. {error}") from error
