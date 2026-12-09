"use client";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import Link from "next/link";
import { TouchKeyboard } from "./touch-keyboard";
import { usePathname } from "next/navigation";
export async function call<T>(
  op: string,
  args: Record<string, unknown> = {},
): Promise<T> {
  if (!isTauri()) throw Error("Available on the installed kiosk.");
  return invoke<T>("station", { input: { op, ...args } });
}
export type State = {
  protocol: number;
  epoch: string;
  mode: string;
  message: string;
  stopping: boolean;
  sample: {
    pid?: number;
    control?: { actions_enabled?: boolean; error?: string };
    capabilities?: {
      base_ready: boolean;
      lift_ready: boolean;
      arms: Record<string, { ready: boolean }>;
    };
    battery?: {
      voltage: number;
      current_a: number;
      state_of_charge: number;
      remaining_capacity_ah: number;
      max_capacity_ah: number;
    };
    imu?: boolean;
    lidar?: boolean;
    cameras?: Record<string, boolean>;
  };
};
export type System = {
  ip: string;
  thermal: { temperature_celsius: number | null; fan_speed_rpm: number | null };
  devices: Record<string, boolean>;
  passwordChanged: boolean;
  runtime: Record<string, string> | null;
};
export function usePoll<T>(op: string, ms: number) {
  const [value, set] = useState<T>();
  useEffect(() => {
    if (!isTauri()) return;
    let live = true,
      timer: ReturnType<typeof setTimeout>;
    async function read() {
      const next = await call<T>(op).catch(() => undefined);
      if (live) {
        set(next);
        timer = setTimeout(read, ms);
      }
    }
    void read();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [op, ms]);
  return value;
}
export function label(s?: State) {
  return !s
    ? "Runtime not connected"
    : s.protocol !== 1
      ? "Runtime update required"
      : s.stopping
        ? "Stopping"
        : s.mode === "idle"
          ? "Standing by"
          : s.mode === "observe"
            ? "Observations only · actions disabled"
            : s.mode === "disarming"
              ? "Disabling actions"
              : s.sample.pid
                ? s.mode === "local"
                  ? "Local drive ready"
                  : "Workstation ready"
                : s.mode + " · " + s.message;
}
export function Nav() {
  const path = usePathname();
  return (
    <nav aria-label="Main">
      {[
        ["/", "Home", "M3 10 12 3l9 7v11h-6v-7H9v7H3Z"],
        ["/robot/", "Robot", "M4 8h16v12H4zM12 8V3M9 13v2m6-2v2"],
        [
          "/settings/",
          "Settings",
          "M3 7h7m4 0h7M3 17h11m4 0h3M10 5h4v4h-4zM14 15h4v4h-4z",
        ],
      ].map(([href, title, d]) => (
        <Link
          key={href}
          href={href}
          prefetch={false}
          aria-current={
            path.replace(/\/$/, "") === href.replace(/\/$/, "")
              ? "page"
              : undefined
          }
        >
          <svg
            width="23"
            height="23"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
            strokeLinejoin="round"
            aria-hidden
          >
            <path d={d} />
          </svg>
          {title}
        </Link>
      ))}
    </nav>
  );
}
export function Overview() {
  const state = usePoll<State>("status", 1000),
    sys = usePoll<System>("system", 12000);
  const s = state?.sample,
    b = s?.battery,
    t = sys?.thermal;
  return (
    <>
      <div className="strip">
        <strong className="indicator">{label(state)}</strong>
        <Link className="action" href="/robot/" prefetch={false}>
          Robot controls →
        </Link>
      </div>
      {sys && !sys.passwordChanged && (
        <Link className="notice" href="/settings/#password" prefetch={false}>
          Review the robot account password in Settings →
        </Link>
      )}
      <div className="tiles">
        <details>
          <summary>
            Battery
            <b>
              {b && b.state_of_charge >= 0 && b.state_of_charge <= 100
                ? b.state_of_charge + "%"
                : "Unavailable"}
            </b>
          </summary>
          {b ? (
            <p>
              {b.voltage} V · {b.current_a} A<br />
              {b.remaining_capacity_ah} of {b.max_capacity_ah} Ah
            </p>
          ) : (
            <p>Waiting for a fresh battery reading.</p>
          )}
        </details>
        <details>
          <summary>
            Temperature
            <b>
              {t?.temperature_celsius != null
                ? t.temperature_celsius.toFixed(1) + " °C"
                : "Unavailable"}
            </b>
          </summary>
          Fan ·{" "}
          {t?.fan_speed_rpm != null ? t.fan_speed_rpm + " RPM" : "Unavailable"}
        </details>
        <Link href="/settings/#network" prefetch={false}>
          Network ↗<b>{sys ? sys.ip || "No address" : "Unavailable"}</b>
        </Link>
      </div>
      <details className="box">
        <summary>Hardware and sensors</summary>
        <p>
          Detected devices have a system path. Live health comes from the robot
          service.
        </p>
        {Object.entries(sys?.devices ?? {}).map(([k, v]) => (
          <div className="row" key={k}>
            {k}
            <span>{v ? "Detected" : "Missing"}</span>
          </div>
        ))}
        {Object.entries({
          ...s?.cameras,
          IMU: s?.imu,
          LiDAR: s?.lidar,
          ...Object.fromEntries(
            Object.entries(s?.capabilities?.arms ?? {}).map(([k, v]) => [
              k + " arm",
              v.ready,
            ]),
          ),
        }).map(([k, v]) => (
          <div className="row" key={k}>
            {k}
            <span>
              {v === undefined
                ? "Awaiting service"
                : v
                  ? "Ready"
                  : "Unavailable"}
            </span>
          </div>
        ))}
      </details>
    </>
  );
}
type Pair = {
  environment: string;
  portal: string;
  status?: string;
};
export function Pairing({ developer = false }: { developer?: boolean }) {
  const [info, set] = useState<Pair>(),
    [error, fail] = useState(""),
    [busy, wait] = useState(false);
  async function run(op: string, name = "") {
    wait(true);
    fail("");
    try {
      set(await call<Pair>(op, { name }));
      return true;
    } catch (e) {
      fail(String(e));
      return false;
    } finally {
      wait(false);
    }
  }
  useEffect(() => {
    if (!isTauri()) return;
    let live = true;
    void call<Pair>("pairStatus")
      .then((value) => {
        if (live) {
          set(value);
        }
      })
      .catch((e) => {
        if (live) fail(String(e));
      });
    return () => {
      live = false;
    };
  }, []);
  return (
    <section className="box">
      <h2>{developer ? "Cloud environment" : "Robot registration"}</h2>
      {developer ? (
        <>
          <p>
            Used on the next workstation start. Each environment keeps separate
            credentials.
          </p>
          {["production", "staging"].map((name) => (
            <button
              key={name}
              disabled={busy || info?.environment === name}
              onClick={() => run("environment", name)}
            >
              {name}
              {name === info?.environment ? " ✓" : ""}
            </button>
          ))}
        </>
      ) : (
        <>
          <p>
            {info?.status === "claimed"
              ? "Paired with " + info.portal
              : "Open Robot connections in the Vulcan app, choose Pair a robot, and enter its one-time code here. Local controls work offline."}
          </p>
          <p>{info?.portal || "Select the cloud environment in Settings."}</p>
          <form
            method="post"
            onSubmit={(event) => {
              event.preventDefault();
              const form = event.currentTarget;
              const code = String(new FormData(form).get("code") || "");
              void run("pair", code).then((ok) => {
                if (ok) form.reset();
              });
            }}
          >
            <label>
              Vulcan pairing code
              <input
                name="code"
                required
                maxLength={32}
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
              />
            </label>
            <button disabled={busy || !info} type="submit">
              Pair robot
            </button>
          </form>
          {info?.status === "claimed" && (
            <button disabled={busy} onClick={() => run("pair")}>
              Check registration
            </button>
          )}
          <TouchKeyboard />
        </>
      )}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
export function Logs() {
  const [open, set] = useState(false);
  return (
    <details className="box" onToggle={(e) => set(e.currentTarget.open)}>
      <summary>Service logs</summary>
      {open && <Tail />}
    </details>
  );
}
function Tail() {
  const lines = usePoll<string>("logs", 2500);
  return <pre>{lines || "No logs available."}</pre>;
}
