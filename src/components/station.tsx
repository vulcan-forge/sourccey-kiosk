"use client";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import Link from "next/link";
import { BatteryIcon, batteryView, type Battery } from "./battery";
import { Icon } from "./icon";
import { HomeUpdateLink } from "./update-activity";
import { Modal } from "./modal";
import { compactAddress } from "./network-address";
import type { Snapshot } from "./device-stats";
import type { AudioState } from "./audio-state";
import { usePathname } from "next/navigation";

const DeviceStats = lazy(() => import("./device-stats"));
const NetworkPanel = lazy(() => import("./wifi-picker"));
const HardwareGrid = lazy(() => import("./hardware-grid"));
const Pairing = lazy(() => import("./pairing"));

export async function call<T>(
  op: string,
  args: Record<string, unknown> = {},
): Promise<T> {
  if (!isTauri()) throw Error("Available on the installed kiosk.");
  return invoke<T>("station", { input: { op, ...args } });
}
export type State = {
  pair_prompt?: string | null;
  protocol: number;
  epoch: string;
  mode: string;
  message: string;
  stopping: boolean;
  runtime?: { implementation?: string; version?: string };
  untorque_available?: boolean;
  maintenance_available?: boolean;
  maintenance_handoff?: boolean;
  maintenance_starting?: boolean;
  qa_sections?: string[];
  qa_results?: Record<
    string,
    {
      result: "passed" | "failed" | "running" | "cancelled" | "unknown";
      reason?: string;
    }
  >;
  maintenance?: {
    job: "calibrate" | "full" | "qa" | "untorque";
    section?: string;
    stage: string;
    detail?: string;
    history?: string[];
    result: "running" | "passed" | "failed" | "cancelled";
    error: string;
  } | null;
  sample: {
    pid?: number;
    control?: {
      actions_enabled?: boolean;
      studio_parts?: string[];
      studio_enabled?: boolean;
      owner?: string | null;
      drivers?: Record<string, string>;
      error?: string;
    };
    capabilities?: {
      base_ready: boolean;
      lift_ready: boolean;
      arms: Record<string, { ready: boolean }>;
    };
    battery?: Battery | null;
    motors?: Record<
      string,
      { connected: boolean | null; age_s: number | null }
    >;
    imu?: boolean | null;
    lidar?: boolean;
    cameras?: Record<string, boolean | null>;
  };
};
export type System = {
  ip: string;
  thermal: { temperature_celsius: number | null; fan_speed_rpm: number | null };
  devices: Record<string, boolean>;
  passwordChanged: boolean;
  runtime: Record<string, string> | null;
};
type Poll = {
  value?: unknown;
  signature?: string | number;
  ms: number;
  listeners: Map<(value: unknown) => void, number>;
  timer?: ReturnType<typeof setTimeout>;
  reading?: boolean;
  refresh?: () => Promise<void>;
  detach?: () => void;
};
const polls = new Map<string, Poll>();

// Native status carries a fresh timestamp and age on each sample. Preserve
// every change to grants, epochs, errors and values, and notify on the exact
// stale thresholds used by the motor and battery indicators.
function displayField(key: string, value: unknown) {
  if (key === "at" || key === "sampled_at") return undefined;
  if (key === "age_s" && typeof value === "number")
    return !Number.isFinite(value) || value < 0
      ? -1
      : value < 10
        ? 0
        : value < 15
          ? 10
          : 15;
  return value;
}

export function refreshRobotStatus() {
  return polls.get("status")?.refresh?.();
}
export function usePoll<T>(op: string, ms: number) {
  const [value, set] = useState<T>();
  useEffect(() => {
    if (!isTauri()) return;
    let poll = polls.get(op);
    const first = !poll;
    if (!poll) {
      poll = { ms, listeners: new Map() };
      polls.set(op, poll);
    }
    const current = poll;
    const faster = ms < current.ms;
    current.ms = Math.min(current.ms, ms);
    const listener = (next: unknown) => set(next as T);
    current.listeners.set(listener, ms);
    if (current.value !== undefined)
      queueMicrotask(() => {
        if (current.listeners.has(listener)) listener(current.value);
      });
    const background = [
      "system",
      "deviceStats",
      "audioStatus",
      "logs",
    ].includes(op);
    function paused() {
      return (
        background && document.documentElement.dataset.screenIdle === "true"
      );
    }
    async function read() {
      if (current.reading || paused()) return;
      current.reading = true;
      clearTimeout(current.timer);
      const revision =
        typeof current.signature === "number" ? current.signature : 0;
      const reply = await call<{
        unchanged?: number;
        displayRevision?: number;
      }>(op, op === "status" ? { displayRevision: revision } : {}).catch(
        () => undefined,
      );
      current.reading = false;
      if (polls.get(op) !== current) return;
      if (op === "status" && revision && reply?.unchanged === revision) {
        current.timer = setTimeout(read, current.ms);
        return;
      }
      // A failed or mismatched response clears both the display and its revision.
      const next: unknown =
        op === "status" && reply?.unchanged !== undefined ? undefined : reply;
      const signature =
        op === "status" && next && typeof reply?.displayRevision === "number"
          ? reply.displayRevision
          : typeof next === "string"
            ? next
            : JSON.stringify(next, op === "status" ? displayField : undefined);
      current.value = next;
      // A live pairing prompt can become displayable after another dialog closes.
      if (
        signature !== current.signature ||
        (op === "status" && (next as State | undefined)?.pair_prompt)
      ) {
        current.signature = signature;
        current.listeners.forEach((_, notify) => notify(next));
      }
      if (!paused()) current.timer = setTimeout(read, current.ms);
    }
    current.refresh = read;
    if (first && background) {
      const pause = () => clearTimeout(current.timer);
      const resume = () => void current.refresh?.();
      window.addEventListener("sourccey:screen-idle", pause);
      window.addEventListener("sourccey:screen-awake", resume);
      current.detach = () => {
        window.removeEventListener("sourccey:screen-idle", pause);
        window.removeEventListener("sourccey:screen-awake", resume);
      };
    }
    if (first || faster) void read();
    return () => {
      current.listeners.delete(listener);
      if (!current.listeners.size) {
        clearTimeout(current.timer);
        current.detach?.();
        polls.delete(op);
      } else current.ms = Math.min(...current.listeners.values());
    };
  }, [op, ms]);
  return value;
}

export function label(s?: State) {
  if (s?.runtime?.implementation === "native" && s.protocol === 1) {
    if (s.stopping) return s.message || "Stopping";
    if (s.maintenance?.result === "running") return s.maintenance.stage;
    if (s.mode === "observe" && s.sample.control?.actions_enabled !== false)
      return "Waiting for observations";
    if (s.mode === "remote" && s.sample.control?.actions_enabled !== true)
      return "Waiting for action confirmation";
  }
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
const armMotors = [
  "Shoulder pan",
  "Shoulder lift",
  "Elbow flex",
  "Wrist flex",
  "Wrist roll",
  "Gripper",
] as const;
const cameras = [
  ["Front left camera", "front_left", "cameraFrontLeft"],
  ["Front bottom camera", "front_bottom", "cameraFrontBottom"],
  ["Front right camera", "front_right", "cameraFrontRight"],
  ["Left wrist camera", "wrist_left", "cameraWristLeft"],
  ["Right wrist camera", "wrist_right", "cameraWristRight"],
] as const;

function hardwareConnections(state?: State, sys?: System, audio?: AudioState) {
  const sample = state?.protocol === 1 ? state.sample : undefined;
  const battery = sample?.battery;
  return [
    ...(["Left", "Right"] as const).flatMap((side) =>
      armMotors.map((motor) => {
        const reading =
          sample?.motors?.[
            `${side.toLowerCase()}_${motor.toLowerCase().replaceAll(" ", "_")}`
          ];
        return {
          name: `${side} ${motor.toLowerCase()}`,
          connected:
            typeof reading?.connected === "boolean" &&
            typeof reading.age_s === "number" &&
            Number.isFinite(reading.age_s) &&
            reading.age_s >= 0 &&
            reading.age_s < 10
              ? reading.connected
              : undefined,
          icon: "robot" as const,
        };
      }),
    ),
    ...cameras.map(([name, key, alias]) => {
      const usb = sys?.devices[alias];
      const reading = sample?.cameras?.[key];
      const reporting = typeof reading === "boolean" ? reading : undefined;
      // A USB device alone cannot confirm a working stream.
      const off =
        reporting === undefined &&
        usb === true &&
        state?.mode === "idle" &&
        !state.stopping;
      return {
        name,
        icon: "camera" as const,
        usb,
        reporting,
        off,
        connected:
          reporting ?? (off ? true : usb === false ? false : undefined),
      };
    }),
    {
      name: "Speakers",
      connected:
        sys?.devices.audio === false
          ? false
          : (audio?.speaker_connected ?? sys?.devices.audio),
      icon: "speaker" as const,
    },
    {
      name: "Microphone",
      connected:
        sys?.devices.microphone === false
          ? false
          : (audio?.microphone_connected ?? sys?.devices.microphone),
      icon: "microphone" as const,
    },
    { name: "IMU", connected: sample?.imu ?? undefined, icon: "chip" as const },
    { name: "LiDAR", connected: sample?.lidar, icon: "lidar" as const },
    {
      name: "Battery",
      icon: "battery" as const,
      connected:
        battery === undefined
          ? undefined
          : !!battery &&
            !batteryView(battery).uncertain &&
            battery.healthy !== false &&
            !battery.error &&
            Number.isFinite(battery.voltage) &&
            (battery.voltage ?? 0) > 0,
    },
  ];
}
export function Nav() {
  const pathname = usePathname();
  const path =
    pathname === "/setup" || pathname.startsWith("/setup/")
      ? "/settings/"
      : pathname;
  return (
    <nav className="side-nav" aria-label="Main">
      {(
        [
          ["/", "Home", "home"],
          ["/robot/", "Robot", "robot"],
          ["/settings/", "Settings", "settings"],
        ] as const
      ).map(([href, title, icon]) => (
        <Link
          key={href}
          href={href}
          prefetch={false}
          aria-current={
            (
              href === "/"
                ? path === "/"
                : path === href.replace(/\/$/, "") || path.startsWith(href)
            )
              ? "page"
              : undefined
          }
        >
          <Icon name={icon} />
          {title}
        </Link>
      ))}
    </nav>
  );
}
type Detail = "battery" | "temperature" | "network";
export function batteryFor(state?: State) {
  return batteryView(state?.protocol === 1 ? state.sample.battery : undefined);
}
function RobotToast({ state }: { state?: State }) {
  const previous = useRef<boolean | undefined>(undefined);
  const [notice, setNotice] = useState("");
  const enabled =
    state?.protocol === 1 && !state.stopping
      ? state.mode === "idle"
        ? false
        : state.mode === "remote" &&
            state.sample.control?.actions_enabled === true
          ? true
          : state.mode === "observe" &&
              state.sample.control?.actions_enabled === false
            ? false
            : undefined
      : undefined;
  useEffect(() => {
    if (enabled === undefined) return;
    if (previous.current !== undefined && previous.current !== enabled)
      setNotice(enabled ? "Robot started" : "Robot stopped");
    previous.current = enabled;
  }, [enabled]);
  useEffect(() => {
    if (!notice) return;
    const timer = setTimeout(() => setNotice(""), 3400);
    return () => clearTimeout(timer);
  }, [notice]);
  return notice ? (
    <div className="robot-toast" role="status">
      {notice}
    </div>
  ) : null;
}
function DeviceButton({ onOpen }: { onOpen: () => void }) {
  const sample = usePoll<Snapshot>("deviceStats", 5000);
  const temp = sample?.thermal?.temperature_celsius;
  const cpu = sample?.cpu?.percent;
  const ram = sample?.ram;
  const memory = ram && ram.total_bytes > 0
    ? (100 * ram.used_bytes) / ram.total_bytes
    : null;
  const percent = (value?: number | null) =>
    value == null ? "—" : Math.round(value) + "%";
  return (
    <button
      type="button"
      className="device-button"
      aria-label="Device stats"
      aria-haspopup="dialog"
      aria-describedby="device-summary"
      onClick={(event) => {
        event.currentTarget.focus({ preventScroll: true });
        onOpen();
      }}
    >
      <Icon name="chip" />
      <span className="header-status-label" id="device-summary">
        Device{temp != null && <span> · {Math.round(temp)}°C</span>}
        <small>CPU {percent(cpu)} · RAM {percent(memory)}</small>
      </span>
    </button>
  );
}

export function HeaderStatus() {
  const state = usePoll<State>("status", 1000),
    sys = usePoll<System>("system", 10000),
    [detail, open] = useState<Detail>();
  const battery = batteryFor(state);
  return (
    <>
      <RobotToast state={state} />
      <div className="header-status">
        <DeviceButton onOpen={() => open("temperature")} />
        <button
          type="button"
          aria-label="Open network settings"
          onClick={(event) => {
            event.currentTarget.focus({ preventScroll: true });
            open("network");
          }}
        >
          <Icon name="network" />
          <span className="header-status-label">
            Network
            <small>{compactAddress(sys?.ip) || "Status unavailable"}</small>
          </span>
        </button>
        <button
          type="button"
          aria-label="Battery information"
          onClick={(event) => {
            // WebKit can leave focus on the body when tapping a button.
            event.currentTarget.focus({ preventScroll: true });
            open("battery");
          }}
        >
          <BatteryIcon view={battery} />
          <span className="header-status-label">
            {battery.charging ? "Charging" : "Battery"}
            <small style={{ color: battery.color }}>{battery.level}</small>
          </span>
        </button>
      </div>
      {detail && (
        <SystemDialog
          detail={detail}
          close={() => open(undefined)}
          state={state}
        />
      )}
    </>
  );
}
export function SystemDialog({
  detail,
  close,
  state,
}: {
  detail: Detail;
  close: () => void;
  state?: State;
}) {
  const battery = batteryFor(state);
  return (
    <Modal
      className={`system-modal${detail === "network" ? " network-modal" : ""}`}
      title={
        detail === "battery"
          ? "Battery Information"
          : detail === "temperature"
            ? "Device performance"
            : "Network Settings"
      }
      close={close}
    >
      {detail === "network" ? (
        <Suspense
          fallback={
            <p className="wifi-loading" role="status">
              <span className="update-spinner" />
              Scanning for Wi-Fi…
            </p>
          }
        >
          <NetworkPanel />
        </Suspense>
      ) : detail === "battery" ? (
        <div className="battery-panel">
          <div className="battery-overview">
            <BatteryIcon view={battery} />
            <strong style={{ color: battery.color }}>{battery.level}</strong>
            <span>{battery.status}</span>
          </div>
          {battery.note && (
            <p
              className={
                battery.uncertain ? "battery-warning" : "dialog-description"
              }
            >
              {battery.note}
            </p>
          )}
          <Readings values={battery.readings} />
          {Object.keys(battery.diagnostics).length > 0 && (
            <details open={battery.uncertain}>
              <summary>Gauge details</summary>
              <Readings values={battery.diagnostics} />
            </details>
          )}
        </div>
      ) : (
        <Suspense fallback={<p role="status">Reading device stats…</p>}>
          <DeviceStats />
        </Suspense>
      )}
    </Modal>
  );
}
function Readings({ values }: { values: Record<string, string> }) {
  return (
    <dl className="system-readings">
      {Object.entries(values).map(([name, value]) => (
        <div className="row" key={name}>
          <dt>{name}</dt>
          <dd>{value}</dd>
        </div>
      ))}
    </dl>
  );
}

export type HardwareDevice = ReturnType<typeof hardwareConnections>[number];

const deviceNames = hardwareConnections()
  .map((device) => device.name)
  .join(", ");

export function Overview() {
  const audio = usePoll<AudioState>("audioStatus", 1500);
  const state = usePoll<State>("status", 1000),
    sys = usePoll<System>("system", 10000),
    [detail, open] = useState<Detail>();
  const battery = batteryFor(state);
  const [hardwareOpen, setHardwareOpen] = useState(false);
  const hardwareRef = useCallback((details: HTMLDetailsElement | null) => {
    // The native summary can be tapped before hydration attaches onToggle.
    if (details?.open) setHardwareOpen(true);
  }, []);
  const [pairOpen, setPairOpen] = useState(false);
  const prompt = state?.pair_prompt;
  useEffect(() => {
    if (!prompt || document.hidden || document.querySelector("dialog[open]"))
      return;
    if (!state || (state.mode !== "idle" && state.mode !== "observe")) return;
    if (
      state.stopping ||
      state.sample.control?.actions_enabled ||
      state.sample.control?.owner
    )
      return;
    if (sessionStorage.getItem("lastPairPrompt") === prompt) return;
    const timer = setTimeout(() => {
      if (document.hidden || document.querySelector("dialog[open]")) return;
      sessionStorage.setItem("lastPairPrompt", prompt);
      setPairOpen(true);
    }, 0);
    return () => clearTimeout(timer);
  }, [prompt, state]);
  const devices = hardwareConnections(state, sys, audio),
    connected = devices.filter((device) => device.connected === true).length;
  return (
    <>
      <section className="box welcome-panel">
        <div className="welcome-heading">
          <div>
            <h1>Welcome back.</h1>
            <p>Here&apos;s how Sourccey is doing today.</p>
          </div>
          <div className="home-links">
            <button type="button" onClick={() => setPairOpen(true)}>
              Pair robot
            </button>
            <HomeUpdateLink />
          </div>
          {pairOpen && (
            <Modal title="Pair robot" close={() => setPairOpen(false)}>
              <Suspense fallback={<p role="status">Opening pairing…</p>}>
                <Pairing quick />
              </Suspense>
            </Modal>
          )}
        </div>
        <div className="tiles">
          <button
            type="button"
            aria-label="Open battery details"
            onClick={() => open("battery")}
          >
            <span>
              <span className="tile-label">
                <BatteryIcon view={battery} />
                {battery.uncertain
                  ? "Check gauge"
                  : battery.charging
                    ? "Charging"
                    : "Battery Life"}
              </span>
              <b style={{ color: battery.color }}>{battery.level}</b>
            </span>
            <Icon name="arrow" className="chevron" />
          </button>
          <button
            type="button"
            aria-label="Open device performance and thermals"
            onClick={() => open("temperature")}
          >
            <span>
              <span className="tile-label">
                <Icon name="temperature" />
                Device stats
              </span>
              <b>
                {sys?.thermal?.temperature_celsius != null
                  ? sys.thermal.temperature_celsius.toFixed(1) + " °C"
                  : "Unavailable"}
              </b>
            </span>
            <Icon name="arrow" className="chevron" />
          </button>
          <button
            type="button"
            aria-label="Open network details"
            onClick={() => open("network")}
          >
            <span>
              <span className="tile-label">
                <Icon name="ethernet" />
                Network
              </span>
              <b className="tile-address">
                {compactAddress(sys?.ip) || "Unavailable"}
              </b>
            </span>
            <Icon name="arrow" className="chevron" />
          </button>
        </div>
        <details
          className="hardware"
          ref={hardwareRef}
          onToggle={(event) => setHardwareOpen(event.currentTarget.open)}
        >
          <summary className="hardware-summary">
            <span>
              Hardware connections{" "}
              <small>
                {connected}/{devices.length} connected
              </small>
            </span>
            <button
              type="button"
              className="icon-button"
              aria-label="Refresh hardware connections"
              disabled={!sys && !state}
              onClick={(event) => {
                event.preventDefault();
                void polls.get("system")?.refresh?.();
                void polls.get("status")?.refresh?.();
                void polls.get("audioStatus")?.refresh?.();
              }}
            >
              <Icon name="refresh" />
            </button>
          </summary>
          <noscript>
            <p aria-label="Hardware connection status">
              {deviceNames}. Enable JavaScript to check connections.
            </p>
          </noscript>
          {hardwareOpen && (
            <Suspense fallback={<p role="status">Opening hardware…</p>}>
              <HardwareGrid
                devices={devices}
                battery={battery}
                audio={audio}
                observationsOff={
                  state?.protocol === 1 &&
                  state.mode === "idle" &&
                  !state.stopping &&
                  state.maintenance?.result !== "running"
                }
                openBattery={() => open("battery")}
              />
            </Suspense>
          )}
        </details>
      </section>
      {sys?.passwordChanged === false && (
        <Link
          className="ssh-reminder"
          href="/settings/#password"
          prefetch={false}
        >
          <span>
            <strong>Secure your robot</strong>
            <small>Still using the default SSH password? Change it here.</small>
          </span>
          <Icon name="arrow" />
        </Link>
      )}
      {detail && (
        <SystemDialog
          detail={detail}
          close={() => open(undefined)}
          state={state}
        />
      )}
    </>
  );
}
export function Logs() {
  const [cleared, setCleared] = useState("");
  const [open, setOpen] = useState(false);
  return (
    <details
      className="robot-logs"
      aria-label="Robot logs"
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>
        Logs
        <Icon name="arrow" className="log-chevron" />
      </summary>
      {open && <Tail cleared={cleared} clear={setCleared} />}
    </details>
  );
}
function Tail({
  cleared,
  clear,
}: {
  cleared: string;
  clear: (marker: string) => void;
}) {
  const lines = usePoll<string>("logs", 2500)?.trim() ?? "";
  // This clears the visible tail only. Service log deletion lives in Settings.
  const position = cleared ? lines.lastIndexOf(cleared) : -1;
  const tail =
    position < 0 ? lines : lines.slice(position + cleared.length).trim();
  return (
    <>
      <button
        type="button"
        className="tail-clear"
        aria-label="Clear logs"
        disabled={!tail}
        onClick={() => clear(lines.split("\n").slice(-3).join("\n"))}
      >
        Clear logs
      </button>
      <pre aria-label="Robot service log output" tabIndex={0}>
        {tail
          ? tail.split("\n").reverse().join("\n")
          : cleared
            ? "No new logs"
            : "Start Robot for logs"}
      </pre>
    </>
  );
}
