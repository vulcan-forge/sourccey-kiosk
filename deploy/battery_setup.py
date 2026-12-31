"""Read-only standard pack checks. Also executed standalone on stdin by provisioning."""

import json
import sys
import time
from contextlib import closing, contextmanager

LEARNED = (0x4203, 0x06)
FACTORY = {(0x0107, 0x00), (0x0107, 0x04)}
ADDRESS = 0x55


class GaugeReader:
    """BQ34Z100-R2, TI SLUUCO5A sections 2.1, 2.2.36 and table 7-1.

    Only read subcommands and page selectors are sent to the device. There
    is no unseal, data, checksum, calibration or flash programming path.
    """

    def __init__(self, bus):
        self.bus = bus
        if (self.control(1), self.control(2)) != (0x0100, 0x0201):
            raise ValueError(
                "Unsupported gauge or firmware. Expected BQ34Z100 0x0100/0x0201."
            )
        self.chem_id = self.control(8)

    def control(self, subcommand):
        if subcommand not in (0, 1, 2, 8):
            raise ValueError("Unsupported gauge read.")
        self.bus.write_word_data(ADDRESS, 0, subcommand)
        time.sleep(0.01)
        return self.bus.read_word_data(ADDRESS, 0)

    def read_df_block(self, cls, index=0):
        if cls not in (36, 48, 64, 80, 81, 82, 88, 89, 104) or not (
            index == 0 or (cls == 80 and index == 1)
        ):
            raise ValueError("Unsupported diagnostic block.")
        if self.control(0) & (1 << 13):
            raise ValueError("Gauge sealed. Cannot verify diagnostic blocks.")
        bus = self.bus
        bus.write_byte_data(ADDRESS, 0x61, 0)
        bus.write_byte_data(ADDRESS, 0x3E, cls)
        bus.write_byte_data(ADDRESS, 0x3F, index)
        time.sleep(0.02)
        data = bytes(bus.read_i2c_block_data(ADDRESS, 0x40, 32))
        checksum = bus.read_byte_data(ADDRESS, 0x60)
        if (
            len(data) != 32
            or data in (bytes(32), b"\xff" * 32)
            or (sum(data) + checksum) & 0xFF != 0xFF
        ):
            raise ValueError(f"Invalid gauge block {cls}/{index} or checksum.")
        return data


@contextmanager
def reader():
    # Import only for direct access. Live status never touches the I2C bus.
    from smbus import SMBus

    with closing(SMBus(1)) as bus:
        yield GaugeReader(bus)


def gauge_state():
    with reader() as gauge:
        chem = gauge.chem_id
        status = gauge.read_df_block(82)[4]
    print(
        f"Gauge 0x0100, firmware 0x0201. Chemistry 0x{chem:04X}, Update Status 0x{status:02X}",
        flush=True,
    )
    return chem, status


def commission():
    try:
        state = gauge_state()
    except (ImportError, OSError, ValueError, TypeError, KeyError) as exc:
        print(f"Battery check skipped. Could not verify gauge. {exc}", flush=True)
        return False
    if state == LEARNED:
        print("Expected GoldenMate chemistry and learned status.")
        return True
    if state in FACTORY:
        print("Factory profile. Commission separately with validated bench tools.")
    else:
        print("Review the existing gauge profile before use.")
    return False


def capacity_warning(data):
    # Flag inconsistent estimates for the standard pack without rewriting learned data.
    full = data.get("max_capacity_ah")
    left = data.get("remaining_capacity_ah")
    return (
        isinstance(full, (int, float))
        and not 0 < full <= 12
        or isinstance(left, (int, float))
        and (not 0 <= left <= 12 or isinstance(full, (int, float)) and left > full)
    )


def report(data):
    if not data or data.get("error"):
        raise ValueError((data or {}).get("error") or "No current battery sample.")
    print(json.dumps(data, indent=2, sort_keys=True))
    chem = data.get("chem_id")
    if isinstance(chem, int):
        print(f"Chemistry 0x{chem:04X} (GoldenMate target 0x4203)")
    if capacity_warning(data):
        print(
            "Check gauge calibration. Capacity conflicts with the rated 10 Ah pack. "
            "Do not rely on the reported percentage."
        )
    if data.get("charge_conflict") is True:
        print("Gauge estimates conflict. Charge percentage and charging state unavailable.")
        return
    voltage = data.get("voltage")
    if (
        not isinstance(voltage, (float, int))
        or not 6 <= voltage <= 18
        or chem != LEARNED[0]
        or not isinstance(data.get("max_error"), (int, float))
        or not 0 <= data["max_error"] < 90
        or data.get("healthy") is False
    ):
        print("Unreliable charge estimate. Check the pack voltage and gauge profile.")
    else:
        current = data.get("current_a")
        if isinstance(current, (float, int)):
            print(
                "Charging" if current > 0 else "Discharging" if current < 0 else "Idle"
            )


def capacity_diagnostics(gauge, bus):
    # BQ34Z100-R2 TRM sections 2.1, 2.2 and 3.2. Read only under the CLI's
    # exclusive hardware lock. Keep raw and unfiltered estimates distinct.
    def word(register):
        return bus.read_word_data(0x55, register)

    scale = bus.read_byte_data(0x55, 0x21)
    if scale < 1:
        raise ValueError("Invalid gauge current scale.")
    state = bytes(gauge.read_df_block(82, 0))
    config = bytes(gauge.read_df_block(64, 0))
    return {
        "current_scale": scale,
        "smoothing_enabled": bool(config[3] & 1),
        "design_mah": word(0x3C) * scale,
        "qmax_mah": int.from_bytes(state[:2], "big") * scale,
        "remaining_mah": word(0x04) * scale,
        "full_charge_mah": word(0x06) * scale,
        "unfiltered_remaining_mah": word(0x68) * scale,
        "unfiltered_full_charge_mah": word(0x6A) * scale,
        "cycle_count": word(0x2C),
        "cc_gain_delta_hex": bytes(gauge.read_df_block(104, 0)[:8]).hex(),
    }


def read_capacities():
    with reader() as gauge:
        return capacity_diagnostics(gauge, gauge.bus)


def check_capacities():
    values = read_capacities()
    print(json.dumps(values, indent=2))
    if (
        values["design_mah"] != 10000
        or values["current_scale"] != 1
        or not 0 < values["qmax_mah"] <= 12000
        or not 0 < values["unfiltered_full_charge_mah"] <= 12000
        or not 0 <= values["remaining_mah"] <= values["full_charge_mah"] <= 12000
        or values["full_charge_mah"] == 0
    ):
        print(
            "Check the 10 Ah profile and current calibration against an independent "
            "measurement before relying on capacity or repeating a learning cycle."
        )
        return False
    return True


def measurements(gauge):
    bus = gauge.bus
    scale = bus.read_byte_data(ADDRESS, 0x21)
    voltage_scale = bus.read_byte_data(ADDRESS, 0x20)
    if min(scale, voltage_scale) < 1:
        raise ValueError("Invalid gauge scaling.")

    def word(reg):
        return bus.read_word_data(ADDRESS, reg)

    current = word(0x0A)
    return dict(
        chem_id=gauge.chem_id,
        voltage=word(8) * voltage_scale / 1000,
        current_a=(current if current < 32768 else current - 65536) * scale / 1000,
        state_of_charge=bus.read_byte_data(ADDRESS, 0x02),
        remaining_capacity_ah=word(4) * scale / 1000,
        max_capacity_ah=word(6) * scale / 1000,
        max_error=bus.read_byte_data(ADDRESS, 0x03),
    )


def diagnose():
    with reader() as gauge:
        report(measurements(gauge))
        state = gauge.chem_id, gauge.read_df_block(82)[4]
        print(f"Update Status 0x{state[1]:02X}")
    if state == LEARNED:
        print("Expected GoldenMate chemistry and learning status.")
    elif state in FACTORY:
        print("Factory profile. Commission separately with validated bench tools.")
    else:
        print("Existing profile needs review.")
    check_capacities()


# Provisioning supplies this file on stdin to the unprivileged system interpreter.
if __name__ == "__main__" and sys.argv == ["-", "--commission"]:
    if not commission():
        raise SystemExit(20)  # Profile unverified.
    # Capacity checks are advisory. They cannot modify the gauge or
    # change the outcome of the mandatory chemistry/learning verification.
    try:
        if not check_capacities():
            raise SystemExit(21)
    except (OSError, ValueError, ImportError, RuntimeError) as exc:
        print(f"Gauge capacity check unavailable. {exc}")
        raise SystemExit(20) from exc
