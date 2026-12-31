"""Compare native UI process costs on a private Xvfb display, no robot commands."""

import argparse
import json
import os
from pathlib import Path
import select
import statistics
import subprocess
import time

HZ = os.sysconf("SC_CLK_TCK")


def proc(pid):
    root = Path("/proc") / str(pid)
    shares = {
        line.split(":")[0]: int(line.split()[1])
        for line in (root / "smaps_rollup").read_text().splitlines()
        if line.startswith("Pss")
    }
    ticks = (root / "stat").read_text().rsplit(")", 1)[1].split()
    return (
        shares["Pss"] / 1024,
        shares["Pss_Anon"] / 1024,
        (int(ticks[11]) + int(ticks[12])) / HZ,
    )


def installed():
    return sorted(
        {
            int(pid)
            for service in Path("/sys/fs/cgroup").rglob("sourccey-kiosk.service")
            for path in service.rglob("cgroup.procs")
            for pid in path.read_text().split()
        }
    )


def totals(pids):
    return tuple(map(sum, zip(*(proc(pid) for pid in pids), strict=True)))


def measure(pids, duration, steps=None):
    values = [totals(pids)]
    start = time.monotonic()
    t = 1
    events = 0
    while time.monotonic() - start < duration:
        now = time.monotonic() - start
        if steps and now >= events * 0.4:
            steps(events)
            events += 1
        if now >= t:
            values.append(totals(pids))
            t += 1
        time.sleep(0.01 if steps else 0.08)
    values.append(totals(pids))
    elapsed = time.monotonic() - start
    return dict(
        seconds=round(elapsed, 3),
        samples=len(values),
        actions=events,
        mean_pss_mib=round(statistics.mean(v[0] for v in values), 2),
        peak_pss_mib=round(max(v[0] for v in values), 2),
        mean_anonymous_pss_mib=round(statistics.mean(v[1] for v in values), 2),
        cpu_seconds=round(values[-1][2] - values[0][2], 3),
        cpu_percent_one_core=round(100 * (values[-1][2] - values[0][2]) / elapsed, 3),
    )


def trial(args, mode):
    env = os.environ.copy()
    env.pop("GDK_DISABLE", None)
    env.pop("GSK_RENDERER", None)
    if mode == "cairo":
        env.update(GDK_DISABLE="gl,vulkan", GSK_RENDERER="cairo")
    if mode == "cairo-only":
        env.update(GSK_RENDERER="cairo")
    p = subprocess.Popen(
        [str(args.exe.resolve()), "--render" if args.export else "--bench"],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    )

    def expect(line):
        if (
            not select.select([p.stdout], [], [], 8)[0]
            or p.stdout.readline().strip() != line
        ):
            raise RuntimeError(f"Did not receive {line!r}")

    def send(action):
        p.stdin.write(action + "\n")
        p.stdin.flush()
        expect("done " + action)

    try:
        expect("ready")
        time.sleep(2)
        if args.export:
            for panel in ["home", "device", "battery", "network"]:
                if panel != "home":
                    send(panel)
                    time.sleep(0.65)
                send("render")
                if panel != "home":
                    send("close")
                    time.sleep(0.2)
            return
        pids = [p.pid]
        result = {"mode": mode, "idle": measure(pids, args.seconds)}
        if not args.quick:
            send("device")
            time.sleep(0.6)
            result["device"] = measure(pids, args.seconds)
            send("close")
            sequence = [
                "device",
                "scroll",
                "scroll",
                "close",
                "battery",
                "close",
                "network",
                "close",
                "hardware",
                "hardware",
            ]
            result["interactions"] = measure(
                pids, 12, lambda i: send(sequence[i % len(sequence)])
            )
            time.sleep(2)
            result["recovered"] = measure(pids, 6)
        print(json.dumps(result), flush=True)
    finally:
        if p.poll() is None:
            p.stdin.write("quit\n")
            p.stdin.flush()
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
        if p.returncode:
            raise RuntimeError(f"GTK4 kiosk exited with code {p.returncode}")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("exe", type=Path)
    cli.add_argument("--seconds", type=int, default=20)
    cli.add_argument(
        "--modes",
        nargs="+",
        choices=["default", "cairo-only", "cairo"],
        default=["cairo"],
    )
    cli.add_argument("--quick", action="store_true")
    cli.add_argument("--export", action="store_true")
    cli.add_argument(
        "--baseline",
        action="store_true",
        help="First sample the installed UI service in its existing state",
    )
    args = cli.parse_args()
    if args.seconds < 2 or args.seconds > 300:
        cli.error("Choose 2 to 300 seconds")
    if not os.environ.get("DISPLAY") or os.environ["DISPLAY"].split(".")[0] in (
        ":0",
        ":1",
    ):
        cli.error("Use a dedicated Xvfb display")
    if args.baseline:
        pids = installed()
        if not pids:
            raise RuntimeError("Installed kiosk not found")
        data = measure(pids, args.seconds)
        if installed() != pids:
            raise RuntimeError("Installed UI changed during measurement")
        print(json.dumps({"installed": data}), flush=True)
    for mode in args.modes:
        trial(args, mode)
