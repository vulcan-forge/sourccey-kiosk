import { usePoll } from "./station";
import { Icon } from "./icon";
import "./device-stats.css";

type Capacity = { used_bytes: number; total_bytes: number };
export type Snapshot = {
  cpu: {
    percent: number | null;
    cores: { id: number; percent: number | null }[];
    frequency_mhz: number | null;
    max_mhz: number | null;
    load_average: number[] | null;
  };
  thermal: {
    temperature_celsius: number | null;
    critical_celsius: number | null;
    fan_speed_rpm: number | null;
  };
  ram: Capacity | null;
  swap: Capacity | null;
  storage: Capacity | null;
};

function Meter({
  label,
  value,
  max,
  text,
}: {
  label: string;
  value?: number | null;
  max?: number | null;
  text: string;
}) {
  return (
    <div className="device-meter">
      <div>
        <dt>{label}</dt>
        <dd>{text}</dd>
      </div>
      {value != null && max != null && max > 0 && (
        <span aria-hidden="true">
          <i style={{ width: Math.min(100, (100 * value) / max) + "%" }} />
        </span>
      )}
    </div>
  );
}

function Space({ label, data }: { label: string; data?: Capacity | null }) {
  const gib = (bytes: number) => (bytes / 2 ** 30).toFixed(2);
  return (
    <Meter
      label={label}
      value={data?.used_bytes}
      max={data?.total_bytes}
      text={
        !data
          ? "Unavailable"
          : data.total_bytes === 0
            ? "Off"
            : gib(data.used_bytes) + " / " + gib(data.total_bytes) + " GiB"
      }
    />
  );
}

const percent = (n?: number | null) =>
  n == null ? "Unavailable" : n.toFixed(1) + "%";

export default function DeviceStats() {
  const sample = usePoll<Snapshot>("deviceStats", 2000);
  const cpu = sample?.cpu;
  const {
    temperature_celsius: temp,
    critical_celsius: limit,
    fan_speed_rpm: fan,
  } = sample?.thermal ?? {};
  const clock = cpu?.frequency_mhz,
    max = cpu?.max_mhz;
  return (
    <div className="device-stats">
      <div className="device-cooling">
        <div>
          <Icon name="temperature" />
          <div>
            CPU temperature
            <strong>
              {temp == null ? "Unavailable" : temp.toFixed(1) + " °C"}
            </strong>
            {limit != null && <small>Critical at {limit} °C</small>}
          </div>
        </div>
        <div>
          <Icon name="chip" />
          <div>
            Cooling fan
            <strong>{fan == null ? "Unavailable" : fan + " RPM"}</strong>
          </div>
        </div>
      </div>
      <dl>
        <Meter
          label="CPU usage"
          value={cpu?.percent}
          max={100}
          text={
            cpu?.percent == null
              ? "Unavailable"
              : percent(cpu.percent) + " / 100%"
          }
        />
        {cpu && cpu.cores.length > 0 && (
          <div className="device-cores">
            <dt className="sr-only">CPU cores</dt>
            {cpu.cores.map((core) => (
              <dd key={core.id}>
                Core {core.id} <b>{percent(core.percent)}</b>
              </dd>
            ))}
          </div>
        )}
        <Meter
          label="CPU clock"
          value={clock}
          max={max}
          text={
            clock == null
              ? "Unavailable"
              : Math.round(clock) +
                (max ? " / " + Math.round(max) : "") +
                " MHz"
          }
        />
        <Space label="RAM" data={sample?.ram} />
        <Space label="Swap" data={sample?.swap} />
        <Space label="Storage" data={sample?.storage} />
        <div className="device-load">
          <dt>Load · 1, 5, 15 min</dt>
          <dd>
            {cpu?.load_average?.map((n) => n.toFixed(2)).join(" · ") ??
              "Unavailable"}
          </dd>
        </div>
      </dl>
    </div>
  );
}
