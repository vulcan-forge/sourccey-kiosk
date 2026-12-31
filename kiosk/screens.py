"""Export a deterministic inventory of GTK pages without calling station services."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import subprocess
import time


ROUTES = [
    "home", "device", "battery", "network", "hardware", "hw-microphone",
    "pair", "robot", "settings", "audio", "networkpage", "power", "system",
    "developer", "developer-maintenance", "logs", "setup", "qa", "qa-lidar",
    "qa-cameras", "calibrate", "chat",
]


def export(exe, compact, routes=ROUTES):
    args = [exe, "--offline", "--render"]
    if compact:
        args.append("--compact")
    with subprocess.Popen(
        args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
    ) as process:

        def send(command):
            print(command, file=process.stdin, flush=True)
            if process.stdout.readline().strip() != "done " + command:
                raise RuntimeError(f"Failed to handle {command}")

        try:
            if process.stdout.readline().strip() != "ready":
                raise RuntimeError("GTK failed to start")
            for name in routes:
                time.sleep(0.06)
                if name in {"device", "battery", "network", "hardware", "hw-microphone"}:
                    send(name)
                else:
                    send("page " + ("network" if name == "networkpage" else name))
                time.sleep(0.32)
                file = ("small-" if compact else "") + name
                send("render " + file)
                size = Path(file + ".png").read_bytes()[16:24]
                actual = (int.from_bytes(size[:4], "big"), int.from_bytes(size[4:], "big"))
                if actual != ((800, 480) if compact else (1024, 600)):
                    raise RuntimeError(f"{name} exported at {actual}")
                if name in {"device", "battery", "network", "pair", "hw-microphone"}:
                    send("close")
        finally:
            if process.poll() is None:
                print("quit", file=process.stdin, flush=True)
                process.wait(timeout=8)
        if process.returncode:
            raise RuntimeError(f"GTK exited with {process.returncode}")
        print(f"Checked {len(routes)} renders at {actual}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--compact", action="store_true")
    parser.add_argument("--parallel", action="store_true", help="Use independent offline windows")
    options = parser.parse_args()
    exe = options.exe.resolve()
    if options.parallel:
        # Start the second window on a top-level page. The hardware dialog and
        # the microphone drill-down stay together in the first window.
        split = ROUTES.index("power")
        with ThreadPoolExecutor(max_workers=2) as pool:
            tasks = [pool.submit(export, exe, options.compact, part)
                     for part in (ROUTES[:split], ROUTES[split:])]
            for task in tasks:
                task.result()
        print(f"Checked all {len(ROUTES)} renders")
    else:
        export(exe, options.compact)
