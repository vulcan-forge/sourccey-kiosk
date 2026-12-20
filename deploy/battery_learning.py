"""Supervised GoldenMate qualification. No motor, charger or load control."""

import json
import math
import statistics
import time
import zipfile
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path.home() / ".local/state/sourccey/battery"
SAMPLE_S = 5
# C/5 for the standard 10 Ah pack. The tighter band is a screening policy,
# not a battery protection limit. See TI SLUUCO5A, chapter 11.
TARGET_MA = 2000
LOW_MA, HIGH_MA = TARGET_MA - 400, TARGET_MA + 400


def save(path, data):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, indent=2, allow_nan=False) + "\n")
    tmp.replace(path)


def stamp():
    return datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S.%fZ")


def sample_host(host):
    state = host()
    sample = state.get("sample") or {}
    control = sample.get("control") or {}
    if (
        state.get("mode") != "observe"
        or state.get("stopping")
        or control.get("actions_enabled") is not False
        or control.get("owner") is not None
    ):
        raise ValueError("Park the robot in observation mode with actions off.")
    b = sample.get("battery") or {}
    if (
        not b.get("healthy")
        or b.get("error")
        or b.get("chem_id") != 0x4203
        or not all(
            type(b.get(k)) in (float, int) and math.isfinite(b[k])
            for k in ("sampled_at", "current_a", "voltage", "max_error")
        )
        or not 0 <= time.time() - b["sampled_at"] < 15
        or not 0 <= b["max_error"] < 90
    ):
        raise ValueError("Missing, stale or invalid battery reading.")
    # Deliberately narrow window for this short trial, never a cutoff circuit.
    if not 12.8 <= b["voltage"] <= 14.6:
        raise ValueError(
            "Outside the short load check window. Stop and check the pack."
        )
    return b


def record(folder, phase, reading=None, **extra):
    event = dict(at=time.time(), phase=phase, **extra)
    if reading is not None:
        event["sample"] = reading
    with (folder / "measurements.jsonl").open("a") as log:
        log.write(json.dumps(event, allow_nan=False) + "\n")
    save(folder / "progress.json", event)
    print(phase, *(f"{key}={value}" for key, value in extra.items()), flush=True)


def new_run(root, kind):
    folder = root / (kind + "-" + stamp())
    folder.mkdir(mode=0o700, parents=True)
    save(root / "latest.json", {"run": folder.name})
    if kind == "bench":
        save(root / "bench.json", {"run": folder.name})
    print("Recording in", folder, flush=True)
    return folder


def latest(root, index="latest.json"):
    if not (root / index).is_file():
        raise ValueError("No saved battery run yet.")
    name = json.loads((root / index).read_text())["run"]
    if not name or Path(name).name != name or name in (".", ".."):
        raise ValueError("Invalid run name.")
    return root / name


def progress(root):
    folder = latest(root)
    event = json.loads((folder / "progress.json").read_text())
    if event["phase"] == "Survey complete" and "settled_samples" not in event:
        # Preserve the raw log. Early surveys included the current filter's ramp.
        with (folder / "measurements.jsonl").open() as log:
            readings = [
                e["mA"]
                for e in map(json.loads, log)
                if e["phase"] == "Measuring robot draw"
            ]
        event.update(check_load(readings))
        print("Recomputed from the last seven fresh readings.")
    age = time.time() - event["at"]
    print(folder.name, json.dumps(event, indent=2))
    print(f"Last event {age:.0f} seconds ago.")
    if event["phase"] in ("Survey complete", COMPLETE):
        return
    if age > 20 or age < 0:
        print("Historical result. Check the operator or monitor before continuing.")


def check_load(currents):
    # The running host reports a filtered current about every five seconds.
    # Use a fixed final window, never pick the best-looking part of the trace.
    draws = [-v for v in currents[-7:]]
    avg = statistics.mean(draws)
    spread = max(draws) - min(draws)
    return dict(
        settled_samples=len(draws),
        mean_draw_ma=round(avg),
        min_draw_ma=min(draws),
        max_draw_ma=max(draws),
        candidate=len(draws) == 7
        and LOW_MA <= min(draws)
        and max(draws) <= HIGH_MA
        and spread <= 400,
    )


def draw_window(host, folder, *, discharge):
    """Detect current changes, never infer that a physical cable is attached."""
    phase = (
        "Unplug the charger now. Leave the robot still."
        if discharge
        else "Reconnect the normal charger now."
    )
    record(folder, phase)
    start = time.monotonic()
    previous = sample_host(host)["sampled_at"]
    detected = None
    readings = []
    while time.monotonic() - start < 150:
        time.sleep(1)
        b = sample_host(host)
        at = b["sampled_at"]
        if not 0 <= at - previous <= 15:
            raise ValueError("Interrupted battery samples. Repeat the check.")
        if at == previous:
            continue
        previous = at
        ma = round(b["current_a"] * 1000)
        now = time.monotonic()
        if detected is None:
            if now - start > 60:
                raise ValueError(
                    "No clear change in current within a minute. Check the charger."
                )
            changed = ma <= -100 if discharge else ma >= -50
            if changed:
                detected = now
                phase = "Measuring robot draw" if discharge else "Checking net current"
        record(folder, phase, b, mA=ma, volts=b["voltage"])
        if detected is None or now - detected < (40 if discharge else 10):
            continue
        if discharge and ma >= 0:
            raise ValueError("Discharge interrupted. Repeat the test.")
        readings.append(ma)
        if discharge and now - detected >= 70:
            if len(readings) < 7:
                if now - detected >= 85:
                    raise ValueError(
                        "Too few fresh samples. Reconnect the charger and check telemetry."
                    )
                continue
            return readings
        if not discharge and len(readings) >= 3 and min(readings[-3:]) >= -50:
            return readings[-3:]
    raise ValueError("Not enough consistent samples. Check the charger.")


def survey(host, root):
    print("Short supervised check only. No gauge writes or motor commands.")
    print(
        "If SSH drops, check the robot and restore normal charging. Do not wait for a cutoff."
    )
    b = sample_host(host)
    if b["voltage"] < 13.2 or b["current_a"] < -0.05:
        raise ValueError("Start with the normal charger connected and a charged pack.")
    folder = new_run(root, "survey")
    try:
        record(folder, "Before unplugging", b)
        summary = check_load(draw_window(host, folder, discharge=True))
        record(folder, "Draw measured", **summary)
        after = draw_window(host, folder, discharge=False)
        net = round(statistics.mean(after))
        record(folder, "Survey complete", **summary, after_ma=net)
        if summary["candidate"]:
            print(
                "Candidate discharge load near 2 A. Verify it with an independent meter."
            )
        else:
            print("Draw outside the steady 2 A screening band. Use a controlled load.")
        if net <= 0:
            print(
                "No net charging observed. Check the charger. A full pack can be idle."
            )
        print("This does not calibrate the gauge or complete a learning cycle.")
    except (Exception, KeyboardInterrupt) as exc:
        record(
            folder,
            "Survey interrupted. Check the pack and charger now.",
            reason=str(exc),
        )
        raise


class Gauge:
    """Read only while holding the kiosk hardware lock with the host stopped."""

    def __init__(self):
        from lerobot_robot_sourccey.battery.configure_bq34z100 import BQ34Z100R2

        self.device = BQ34Z100R2(1, 0x55)
        control = self.device.read_control_subcmd
        if (control(1), control(2), control(8)) != (0x0100, 0x0201, 0x4203):
            raise ValueError(
                "Expected BQ34Z100-R2 firmware 0201 and GoldenMate chemistry 4203."
            )

    def block(self, cls, index=0):
        data = bytes(self.device.read_df_block(cls, index))
        if len(data) != 32 or data in (bytes(32), b"\xff" * 32):
            raise ValueError(f"Unreadable gauge block {cls}/{index}.")
        return data

    def read(self):
        from smbus2 import SMBus

        cs = self.device.read_control_subcmd(0)
        state = self.block(82)
        with SMBus(1) as bus:

            def word(reg):
                return bus.read_word_data(0x55, reg)

            if bus.read_byte_data(0x55, 0x21) != 1 or word(0x3C) != 10000:
                raise ValueError(
                    "Check current scaling and design capacity before continuing."
                )
            raw = word(0x0A)
            flags = word(0x0E)
            return dict(
                mv=word(8),
                ma=raw if raw < 32768 else raw - 65536,
                temp_c=round(word(12) / 10 - 273.15, 1),
                flags=flags,
                control=cs,
                fc=bool(flags & 0x200),
                rest=bool(flags & 0x80),
                qen=bool(cs & 1),
                vok=bool(cs & 2),
                rup_dis=bool(cs & 4),
                status=state[4],
                qmax=int.from_bytes(state[:2], "big"),
                remaining=word(4),
                fcc=word(6),
                cycles=word(0x2C),
            )

    def snapshot(self):
        # TI SLUUCO5A table 7-1. Include both Ra tables, state and calibration.
        blocks = {
            str(cls): self.block(cls).hex()
            for cls in (36, 48, 64, 80, 81, 82, 88, 89, 104)
        }
        blocks["80.1"] = self.block(80, 1).hex()
        return dict(
            device="0100",
            firmware="0201",
            chemistry="4203",
            design_mah=10000,
            blocks=blocks,
            sample=self.read(),
            at=time.time(),
        )


def backup(gauge, root):
    snapshot = gauge.snapshot()
    path = root / ("backup-" + stamp() + ".json")
    save(path, snapshot)
    print("Saved gauge data snapshot", path)
    return snapshot


def calibrate(gauge, root, reference_ma, reference_mv):
    """Compare simultaneous independent references. Never infer gain from nominal Ah."""
    if not (1000 <= abs(reference_ma) <= 3000 and 12000 <= reference_mv <= 14600):
        raise ValueError(
            "Use a stable 1–3 A reference and 12–14.6 V pack-equivalent supply."
        )
    # A failed repeat must invalidate any earlier pass.
    save(root / "reference.json", {"within_tolerance": False})
    before = backup(gauge, root)
    readings = []
    for _ in range(10):
        time.sleep(1)
        readings.append(gauge.read())
    currents = [s["ma"] for s in readings]
    voltages = [s["mv"] for s in readings]
    if (
        min(v * reference_ma for v in currents) <= 0
        or max(currents) - min(currents) > 50
        or max(voltages) - min(voltages) > 50
    ):
        raise ValueError(
            "Unstable measurements or current direction mismatch. Repeat at a steady load."
        )
    ma = statistics.mean(currents)
    mv = statistics.mean(voltages)
    report = dict(
        at=time.time(),
        cc_gain_delta=before["blocks"]["104"][:16],
        reference_ma=reference_ma,
        reference_mv=reference_mv,
        measured_ma=ma,
        measured_mv=mv,
        current_error_pct=round(100 * (ma / reference_ma - 1), 2),
        voltage_error_mv=round(mv - reference_mv, 1),
        within_tolerance=abs(ma - reference_ma) <= 0.02 * abs(reference_ma)
        and abs(mv - reference_mv) <= 50,
    )
    save(root / "reference.json", report)
    print(json.dumps(report, indent=2))
    if not report["within_tolerance"]:
        raise ValueError(
            "Reference mismatch. Correct the board calibration with TI bqStudio and retest."
        )
    print("Reference check passed at this load. No calibration registers changed.")


CHARGE = "Connect the charger"
CHARGING = "Charging"
FULL = "Full detected. Disconnect charger and load for rest"
READY = "Ready for protected 2 A bench load"
DRAIN = "Discharging under external cutoff"
EMPTY = "Load removed. Leave charger and load disconnected"
LEARNED = "Learning observed"
COMPLETE = "Ready for review"


class Cycle:
    """Observe TI SLUUCO5A figure 11-2 from a prepared, unlearned gauge."""

    def __init__(self, snapshot):
        self.phase = CHARGE
        self.since = None
        self.last = None
        self.start = None
        self.low_seen = False
        self.delivered_mah = 0.0
        blocks = snapshot["blocks"]
        thresholds = bytes.fromhex(blocks["81"])
        self.quit_ma = int.from_bytes(thresholds[4:6], "big")
        self.charge_ma = int.from_bytes(thresholds[2:4], "big")
        self.discharge_ma = int.from_bytes(thresholds[:2], "big")
        self.end_mv = 4 * int.from_bytes(bytes.fromhex(blocks["80.1"])[21:23], "big")
        if not (
            0 < self.quit_ma < min(self.charge_ma, self.discharge_ma)
            and 10000 <= self.end_mv <= 12800
            and bytes.fromhex(blocks["64"])[7] == 4
        ):
            raise ValueError("Check 4S settings, termination and current thresholds.")
        if snapshot["sample"]["status"] != 4 or snapshot["sample"]["fc"]:
            raise ValueError(
                "Start with a prepared 0x04 gauge. A previously learned 0x06 is not a new cycle."
            )

    def step(self, s, now):
        if self.start is None:
            self.start = now
        if (
            self.last is not None and not 0 <= now - self.last <= 20
        ) or now - self.start > 72 * 3600:
            raise ValueError("Interrupted or expired run.")
        # Integrate against elapsed time, not the nominal scheduler period.
        elapsed = 0 if self.last is None else now - self.last
        self.last = now
        ma = s["ma"]
        status = s["status"]
        if (
            not s["qen"]
            or s["flags"] & 0xFC00
            or not 0 <= s["temp_c"] <= 45
            or not 10000 <= s["mv"] <= 14600
            or not -3300 <= ma <= 5000
        ):
            raise ValueError(
                "Gauge fault or outside monitoring limits. Check the bench immediately."
            )
        quiet = abs(ma) < self.quit_ma
        rested = quiet and s["rest"] and not s["vok"] and not s["rup_dis"]
        if self.phase == CHARGE:
            if status != 4 or ma <= -self.quit_ma:
                raise ValueError("Unexpected starting state or discharge.")
            if ma >= self.charge_ma and s["vok"]:
                self.phase = CHARGING
        elif self.phase == CHARGING:
            if ma <= -self.quit_ma or status not in (4, 5):
                raise ValueError(
                    "Unexpected discharge or learning state during charge."
                )
            if s["fc"]:
                self.phase = FULL
            elif quiet:
                raise ValueError("Charging stopped without a full-charge indication.")
        elif self.phase == FULL:
            if status not in (4, 5) or ma <= -self.quit_ma:
                raise ValueError("Load present during charge relaxation.")
            if not quiet:
                self.since = None
            elif self.since is None:
                self.since = now
            elif now - self.since >= 7200 and rested and status == 5:
                self.phase = READY
                self.since = None
        elif self.phase == READY:
            if status != 5 or ma >= self.charge_ma or s["mv"] <= self.end_mv:
                raise ValueError("Expected 0x05 and charger disconnected.")
            if ma <= -self.discharge_ma:
                self.phase = DRAIN
                self.since = now
        elif self.phase == DRAIN:
            self.delivered_mah += max(0, -ma) * elapsed / 3600
            if s["mv"] <= self.end_mv + 100 and now - self.since > 30:
                self.low_seen = True
            if ma <= -self.quit_ma and s["mv"] <= self.end_mv:
                raise ValueError(
                    "Remove load immediately. Termination reached under load."
                )
            if quiet and self.low_seen:
                if not 8000 <= self.delivered_mah <= 12000:
                    raise ValueError("Unexpected discharge throughput. Check the log.")
                self.phase = EMPTY
                self.since = now
            elif (
                status != 5
                or ma >= self.quit_ma
                or s["rup_dis"]
                or (
                    now - self.since > 30
                    and (not s["vok"] or not LOW_MA <= -ma <= HIGH_MA)
                )
            ):
                raise ValueError(
                    "Discharge interrupted, outside target band or resistance learning blocked."
                )
        elif self.phase == EMPTY:
            if not quiet or status not in (5, 6):
                raise ValueError("Final relaxation interrupted.")
            if now - self.since >= 18000 and rested and status == 6:
                if not (
                    8000 <= s["qmax"] <= 12000
                    and 8000 <= s["fcc"] <= 12000
                    and 0 <= s["remaining"] <= s["fcc"]
                ):
                    raise ValueError(
                        "0x06 detected but capacity remains suspect. Review the log."
                    )
                self.phase = LEARNED
        return self.phase


def monitor(gauge, root):
    before = backup(gauge, root)
    cycle = Cycle(before)
    if not (root / "reference.json").is_file():
        raise ValueError("Complete the independent reference check before learning.")
    reference = json.loads((root / "reference.json").read_text())
    if (
        not reference["within_tolerance"]
        or not 0 <= time.time() - reference["at"] < 86400
        or reference["cc_gain_delta"] != before["blocks"]["104"][:16]
    ):
        raise ValueError(
            "Repeat the independent reference check on this board before learning."
        )
    folder = new_run(root, "bench")
    save(folder / "before.json", before)
    save(folder / "reference.json", reference)
    try:
        while True:
            s = gauge.read()
            phase = cycle.step(s, time.monotonic())
            record(
                folder,
                phase,
                s,
                volts=s["mv"] / 1000,
                mA=s["ma"],
                status=hex(s["status"]),
                delivered_mah=round(cycle.delivered_mah),
            )
            if phase == LEARNED:
                after = gauge.snapshot()
                if after["sample"]["status"] != 6 or all(
                    before["blocks"][k][4:] == after["blocks"][k][4:]
                    for k in ("88", "89")
                ):
                    raise ValueError("No verified update to resistance data.")
                save(folder / "after.json", after)
                record(folder, COMPLETE, s, delivered_mah=round(cycle.delivered_mah))
                return
            time.sleep(SAMPLE_S)
    except (Exception, KeyboardInterrupt) as exc:
        record(folder, "Monitor stopped. Check bench immediately", reason=str(exc))
        raise


def export(root):
    folder = latest(root, "bench.json")
    event = json.loads((folder / "progress.json").read_text())
    if event["phase"] != COMPLETE:
        raise ValueError(
            "No verified fresh learning transition. Keep the existing golden image."
        )
    target = root / (folder.name + "-review.zip")
    with zipfile.ZipFile(target, "x", zipfile.ZIP_DEFLATED) as output:
        for name in (
            "before.json",
            "reference.json",
            "measurements.jsonl",
            "after.json",
            "progress.json",
        ):
            output.write(folder / name, name)
    print(
        "Review bundle only. Generate the programming image with bqStudio after validation.",
        target,
    )
