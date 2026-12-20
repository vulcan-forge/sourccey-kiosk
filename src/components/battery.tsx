export type Battery = {
  healthy?: boolean;
  enabled?: boolean;
  error?: string | null;
  age_s?: number;
  voltage?: number;
  current_a?: number;
  state_of_charge?: number;
  remaining_capacity_ah?: number;
  max_capacity_ah?: number;
  max_error?: number;
  chem_id?: number;
};

function finite(n: unknown): n is number {
  return typeof n === "number" && Number.isFinite(n);
}

// Rating of the standard GoldenMate pack, independent of the gauge's FCC.
const ratedAh = 10;

function chargeColor(percent: number | null, fault: boolean) {
  if (fault) return "#f87171";
  if (percent === null) return "var(--color-muted)";
  if (percent < 10) return "#f87171";
  if (percent <= 25) return "#facc15";
  return percent > 75 ? "#34d399" : "var(--color-text)";
}

export function batteryView(sample?: Battery | null) {
  const b =
    sample &&
    sample.enabled !== false &&
    sample.healthy !== false &&
    !sample.error &&
    (sample.age_s === undefined ||
      (finite(sample.age_s) && sample.age_s >= 0 && sample.age_s < 15))
      ? sample
      : undefined;
  // Broad plausibility bounds for the 4S pack, not charging or cutoff limits.
  const badVoltage = finite(b?.voltage) && (b.voltage < 6 || b.voltage > 18);
  const uncertain =
    (!!sample && !b) ||
    (!!b && !finite(b.voltage)) ||
    badVoltage ||
    (finite(b?.chem_id) && b.chem_id !== 0x4203) ||
    (b?.max_error != null &&
      (!finite(b.max_error) || b.max_error < 0 || b.max_error >= 90));
  const voltage = !badVoltage && finite(b?.voltage) ? b.voltage : null;
  const valid = voltage !== null && !uncertain;
  const soc = b?.state_of_charge;
  const percent =
    valid && finite(soc) && soc >= 0 && soc <= 100 ? Math.round(soc) : null;
  const full = b?.max_capacity_ah;
  const left = b?.remaining_capacity_ah;
  // This is a plausibility warning, never a correction to the measured charge.
  const capacityWarning =
    valid &&
    ((finite(full) && (full <= 0 || full > ratedAh * 1.2)) ||
      (finite(left) &&
        (left < 0 || left > ratedAh * 1.2 || (finite(full) && left > full))));
  const capacity =
    valid && !capacityWarning && finite(full) && full > 0 ? full : null;
  const current = valid && finite(b?.current_a) ? b.current_a : null;
  const charging = current !== null && current > 0;
  const level =
    percent === null
      ? "Unavailable"
      : (capacityWarning ? "≈" : "") + percent + "%";
  const status =
    current === null
      ? "Unknown"
      : charging
        ? "Charging"
        : current < 0
          ? "Discharging"
          : "Idle";
  const chem =
    finite(b?.chem_id) &&
    Number.isInteger(b.chem_id) &&
    b.chem_id >= 0 &&
    b.chem_id <= 65535
      ? "0x" + b.chem_id.toString(16).padStart(4, "0")
      : null;
  return {
    percent,
    level,
    charging,
    uncertain,
    capacityWarning,
    color: chargeColor(percent, uncertain || sample === null),
    note:
      sample === null
        ? "No battery reading. Check the gauge connection and the I2C bus."
        : uncertain
          ? "Gauge readings are unreliable. Check the pack voltage and gauge setup. Charging cannot be confirmed from the cable alone."
          : capacityWarning
            ? "Check gauge calibration. Capacity is inconsistent with the 10 Ah pack. The charge percentage may be inaccurate."
            : !b
              ? "Waiting for fresh battery readings."
              : "The lightning bolt appears when current flows into the battery. A plugged-in charger can be idle.",
    readings: {
      "Battery Life": level,
      "Charge status": status,
      Voltage: voltage === null ? "Unavailable" : voltage.toFixed(2) + " V",
      Current:
        current === null ? "Unavailable" : Math.abs(current).toFixed(3) + " A",
      "Rated capacity": "10 Ah · 128 Wh",
      "Remaining estimate":
        capacity !== null && finite(left) && left >= 0 && left <= capacity
          ? left.toFixed(2) + " Ah"
          : "Unavailable",
      "Full charge estimate":
        capacity === null ? "Unavailable" : capacity.toFixed(2) + " Ah",
      ...(finite(b?.max_error) && b.max_error >= 0 && b.max_error <= 100
        ? { "Gauge MaxError": b.max_error + "%" }
        : {}),
      ...(chem
        ? {
            "Chemistry ID":
              chem + (chem !== "0x4203" ? " · 4S default is 0x4203" : ""),
          }
        : {}),
    },
  };
}

export function BatteryIcon({
  view,
  className,
}: {
  view: ReturnType<typeof batteryView>;
  className?: string;
}) {
  const { percent, charging, color } = view;
  return (
    <svg
      aria-hidden="true"
      className={className}
      width="24"
      height="20"
      viewBox="0 0 28 20"
      style={{ color }}
      fill="currentColor"
    >
      <rect
        x="1"
        y="3"
        width="23"
        height="14"
        rx="3"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.8"
      />
      <rect x="25.5" y="7" width="2" height="6" rx="1" />
      {percent !== null && (
        <rect x="3.5" y="5.5" width={(18 * percent) / 100} height="9" rx="1" />
      )}
      {charging && (
        <path
          d="M14 1 7 11h5l-1 8 7-11h-5Z"
          fill="white"
          stroke="#0f172a"
          strokeWidth="1.3"
          strokeLinejoin="round"
        />
      )}
    </svg>
  );
}
