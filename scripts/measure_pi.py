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
    # The kiosk runs in the user's service tree. Include all descendants
    # through the enclosing cgroup instead of adding shared pages once per PID.
    groups = {}
    for unit in UNITS:
        for path in root.rglob(unit):
            try:
                if counters(path / "cgroup.events").get("populated"):
                    groups[str(path.relative_to(root))] = path
            except OSError:
                continue
    return groups


def read_pss(folder, proc):
    """Proportional shares in KiB. Reject partial snapshots during process churn."""

    def members():
        return {
            pid
            for path in folder.rglob("cgroup.procs")
            for pid in path.read_text().split()
            if pid.isdigit()
        }

    pids = members()
    if not pids:
        raise RuntimeError("No visible processes")
    roles = {}
    for pid in pids:
        process = proc / pid
        name = (process / "comm").read_text().strip()
        # Keep older release categories for comparisons during rollout.
        if name == "sourccey-gtk4":
            role = "gtk4"
        elif name.startswith("WebKitWeb"):
            role = "webkit_web"
        elif name.startswith("WebKitNetwork"):
            role = "webkit_network"
        elif name.startswith("WebKit"):
            role = "webkit_other"
        else:
            role = "app"
        roles[role] = roles.get(role, 0) + counters(process / "smaps_rollup")["Pss"]
    if pids != members():
        raise RuntimeError("Service processes changed during sample")
    return roles


def sample_pss(summary, folder, proc):
    try:
        roles = read_pss(folder, proc)
    except (OSError, KeyError, RuntimeError) as exc:
        summary["pss_error"] = str(exc)
        return
    total = sum(roles.values())
    summary["pss_samples"] = summary.get("pss_samples", 0) + 1
    summary["max_pss_mib"] = max(summary.get("max_pss_mib", 0), round(total / 1024, 2))
    sums = summary.setdefault("pss_kib", {})
    for role, value in roles.items():
        sums[role] = sums.get(role, 0) + value


def sample_memory(summary, folder):
    used = int((folder / "memory.current").read_text())
    summary["max_sampled_mib"] = max(
        summary.get("max_sampled_mib", 0), round(used / MIB, 2)
    )
    summary["sum_bytes"] = summary.get("sum_bytes", 0) + used
    # The kernel includes shmem in file. Never add these peaks.
    try:
        stats = counters(folder / "memory.stat")
    except OSError:
        stats = {}
        summary["memory_breakdown_incomplete"] = True
    for key in ("anon", "file", "shmem"):
        if key in stats:
            field = f"max_sampled_{key}_mib"
            summary[field] = max(summary.get(field, 0), round(stats[key] / MIB, 2))


def measure(
    seconds,
    proc=Path("/proc"),
    root=Path("/sys/fs/cgroup"),
    clock=time.monotonic,
    sleep=time.sleep,
    pss=False,
):
    if not (root / "cgroup.controllers").exists():
        raise RuntimeError("Linux cgroup v2 is required")
    groups = discover(root)
    result = {
        name: (
            {}
            if (folder / "memory.current").is_file()
            else {"no_memory_controller": True}
        )
        for name, folder in groups.items()
    }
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
                cpu = counters(folder / "cpu.stat")["usage_usec"]
                oom = None
                if "no_memory_controller" not in summary:
                    sample_memory(summary, folder)
                    oom = counters(folder / "memory.events")["oom_kill"]
                if pss or "no_memory_controller" in summary:
                    sample_pss(summary, folder, proc)
                identity = folder.stat().st_ino
                first_cpu, first_oom, first_id = initial.setdefault(
                    name, (cpu, oom, identity)
                )
                if (
                    identity != first_id
                    or cpu < first_cpu
                    or (oom is not None and oom < first_oom)
                ):
                    raise RuntimeError("Service restarted. Repeat measurement.")
                if oom is not None:
                    summary["oom_kills"] = oom - first_oom
                summary["cpu_seconds"] = (cpu - first_cpu) / 1e6
            except (OSError, ValueError, KeyError, RuntimeError) as exc:
                summary.clear()
                summary["error"] = str(exc)
        elapsed = clock() - start
        if elapsed >= seconds:
            break
        sleep(min(1, seconds - elapsed))
    after = counters(proc / "vmstat")
    for summary in result.values():
        if "error" not in summary:
            if "sum_bytes" in summary:
                summary["mean_sampled_mib"] = round(
                    summary.pop("sum_bytes") / samples / MIB, 2
                )
            if "pss_kib" in summary:
                sums = summary.pop("pss_kib")
                divisor = summary["pss_samples"] * 1024
                summary["mean_pss_mib"] = round(sum(sums.values()) / divisor, 2)
                summary["mean_pss_by_role_mib"] = {
                    key: round(value / divisor, 2)
                    for key, value in sorted(sums.items())
                }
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
    cli.add_argument(
        "--pss",
        action="store_true",
        help="Include process memory shares (automatic without the memory controller)",
    )
    args = cli.parse_args()
    if not 1 <= args.seconds <= 86400:
        cli.error("Use 1 to 86400 seconds")
    try:
        print(json.dumps(measure(args.seconds, pss=args.pss), indent=2))
    except (OSError, KeyError, RuntimeError) as error:
        raise SystemExit(f"Cannot read Pi counters. {error}") from error
