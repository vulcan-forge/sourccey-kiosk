"use client";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  lazy,
  Suspense,
  useEffectEvent,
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
import type { AudioState } from "./audio-state";
const NetworkPanel = lazy(() => import("./wifi-picker"));
import { usePathname } from "next/navigation";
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
  signature?: string;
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
    const background = ["system", "audioStatus", "logs"].includes(op);
    function paused() {
      return background && document.documentElement.dataset.screenIdle === "true";
    }
    async function read() {
      if (current.reading || paused()) return;
      current.reading = true;
      clearTimeout(current.timer);
      const next = await call(op).catch(() => undefined);
      current.reading = false;
      if (polls.get(op) !== current) return;
      const signature =
        typeof next === "string"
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
export function HeaderStatus() {
  const state = usePoll<State>("status", 1000),
    sys = usePoll<System>("system", 10000),
    [detail, open] = useState<Detail>();
  const battery = batteryFor(state);
  return (
    <>
      <RobotToast state={state} />
      <div className="header-status">
        <button
          type="button"
          aria-label="Battery information"
          onClick={() => open("battery")}
        >
          <BatteryIcon view={battery} />
          <span className="header-status-label">
            {battery.charging ? "Charging" : "Battery"}
            <small style={{ color: battery.color }}>{battery.level}</small>
          </span>
        </button>
        <button
          type="button"
          aria-label="Open network settings"
          onClick={() => open("network")}
        >
          <Icon name="network" />
          <span className="header-status-label">
            Network<small>{compactAddress(sys?.ip) || "Status unavailable"}</small>
          </span>
        </button>
      </div>
      {detail && (
        <SystemDialog
          detail={detail}
          close={() => open(undefined)}
          state={state}
          sys={sys}
        />
      )}
    </>
  );
}
export function SystemDialog({
  detail,
  close,
  state,
  sys,
}: {
  detail: Detail;
  close: () => void;
  state?: State;
  sys?: System;
}) {
  const battery = batteryFor(state),
    thermal = sys?.thermal;
  return (
    <Modal
      className={`system-modal${detail === "network" ? " network-modal" : ""}`}
      title={
        detail === "battery"
          ? "Battery Information"
          : detail === "temperature"
            ? "Temperature & Cooling"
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
        <>
          <p className="dialog-description">
            Processor temperature and active fan readings.
          </p>
          <Readings
            values={{
              Temperature:
                thermal?.temperature_celsius != null
                  ? thermal.temperature_celsius.toFixed(1) + " °C"
                  : "Unavailable",
              "Fan Speed":
                thermal?.fan_speed_rpm != null
                  ? thermal.fan_speed_rpm + " RPM"
                  : "Unavailable",
            }}
          />
        </>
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

type HardwareDevice = ReturnType<typeof hardwareConnections>[number];

function HardwareInfo({
  device,
  audio,
  observationsOff,
  close,
}: {
  device: HardwareDevice;
  observationsOff: boolean;
  audio?: AudioState;
  close: () => void;
}) {
  const { name, connected, icon } = device;
  const mic = icon === "microphone";
  const sound = mic || icon === "speaker";
  const enabled = mic ? audio?.microphone_enabled : audio?.playback_enabled;
  const allowed = mic ? audio?.microphone_allowed : audio?.playback_allowed;
  const error = mic
    ? audio?.microphone_error || audio?.listening?.error
    : audio?.speaker_error;
  const active = mic ? audio?.capturing : audio?.playing;
  const status =
    device.icon === "camera" && device.off
      ? "Off"
      : connected === undefined
        ? "Not checked"
        : connected
          ? "Connected"
          : icon === "chip"
            ? "No sensor data"
            : "Unavailable";
  let explanation =
    connected === undefined
      ? "Waiting for a fresh reading from the robot host."
      : connected
        ? "The host is receiving fresh readings."
        : "Check the device connection and refresh the hardware list.";
  if (sound) {
    if (error) explanation = error;
    else if (!audio || !audio.executor_available || audio.execution_fenced)
      explanation =
        "The host audio service is unavailable. Check the host and refresh Audio settings.";
    else if (allowed === false)
      explanation = "The robot audio profile blocks this device.";
    else if (connected === false)
      explanation =
        "Check the USB connection and the device selected in the robot audio profile.";
    else if (connected && enabled === false)
      explanation = mic
        ? "Yellow means the microphone is connected but switched off. Turn it on in Audio settings to allow recording."
        : "Yellow means the speakers are connected but switched off. Turn them on in Audio settings to allow playback.";
    else if (connected && enabled)
      explanation = mic
        ? "The microphone is enabled. Recording starts separately."
        : "Playback is enabled. Check the volume if you cannot hear sound.";
  } else if (device.icon === "camera") {
    if (device.reporting === true)
      explanation = "The robot host is receiving frames from this camera.";
    else if (device.usb === false)
      explanation =
        "The Pi cannot detect this camera at its assigned USB port. Check the cable and port, then refresh Hardware connections.";
    else if (device.reporting === false)
      explanation =
        "The host is not receiving frames. Check the USB connection and make sure another app is not using the camera.";
    else if (observationsOff)
      explanation =
        "Observations are off. To check the camera, open Developer Settings → Robot maintenance and select “Start observations only”.";
    else
      explanation =
        "Waiting for the robot host to report this camera’s status.";
  } else if (
    observationsOff &&
    connected === undefined &&
    (icon === "chip" || icon === "robot")
  ) {
    explanation =
      "Observations are off. To check the IMU and arms, open Developer Settings → Robot maintenance and select “Start observations only”.";
  } else if (icon === "chip") {
    explanation =
      connected === true
        ? "The host is receiving motion and orientation sensor readings."
        : connected === false
          ? "The host has no healthy motion sensor reading. Check the Pi IMU drivers (gpiod and Blinka), then the I2C connection."
          : "Waiting for motion sensor readings from the observation host.";
  }
  return (
    <Modal title={name} close={close} className="system-modal">
      <p className="dialog-description">{explanation}</p>
      <dl className="system-readings">
        <div className="row">
          <dt>Connection</dt>
          <dd>{status}</dd>
        </div>
        {device.icon === "camera" && (
          <>
            <div className="row">
              <dt>USB device</dt>
              <dd>
                {device.usb === undefined
                  ? "Not checked"
                  : device.usb
                    ? "Detected"
                    : "Not detected"}
              </dd>
            </div>
            <div className="row">
              <dt>Camera feed</dt>
              <dd>
                {device.off
                  ? "Off"
                  : device.reporting === undefined
                    ? "Not checked"
                    : device.reporting
                      ? "Receiving frames"
                      : "No frames"}
              </dd>
            </div>
          </>
        )}
        {sound && (
          <>
            <div className="row">
              <dt>{mic ? "Microphone" : "Playback"} switch</dt>
              <dd>
                {enabled === undefined ? "Unknown" : enabled ? "On" : "Off"}
              </dd>
            </div>
            <div className="row">
              <dt>Activity</dt>
              <dd>
                {active === undefined
                  ? "Unknown"
                  : active
                    ? mic
                      ? "Recording"
                      : "Playing"
                    : "Idle"}
              </dd>
            </div>
            {!mic &&
              audio?.volume_supported &&
              audio.volume_percent != null && (
                <div className="row">
                  <dt>Volume</dt>
                  <dd>{audio.volume_percent}%</dd>
                </div>
              )}
          </>
        )}
      </dl>
      {sound && (
        <Link
          className="action primary hardware-settings-link"
          href="/settings/audio/"
          prefetch={false}
        >
          Open Audio settings <Icon name="arrow" />
        </Link>
      )}
    </Modal>
  );
}

export function Overview() {
  const audio = usePoll<AudioState>("audioStatus", 1500);
  const state = usePoll<State>("status", 1000),
    sys = usePoll<System>("system", 10000),
    [detail, open] = useState<Detail>();
  const battery = batteryFor(state);
  const [selected, select] = useState<string>();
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
    current = devices.find((device) => device.name === selected),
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
              <Pairing quick />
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
            aria-label="Open temperature and cooling details"
            onClick={() => open("temperature")}
          >
            <span>
              <span className="tile-label">
                <Icon name="temperature" />
                Temperature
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
              <b className="tile-address">{compactAddress(sys?.ip) || "Unavailable"}</b>
            </span>
            <Icon name="arrow" className="chevron" />
          </button>
        </div>
        <details className="hardware">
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
          <div
            className="hardware-grid"
            aria-label="Hardware connection status"
          >
            {devices.map((device) => {
              const { name, connected, icon } = device;
              const isAudio = name === "Microphone" || name === "Speakers";
              const issue =
                name === "Speakers"
                  ? audio?.speaker_error
                  : name === "Microphone"
                    ? audio?.microphone_error
                    : undefined;
              const disabled =
                connected === true &&
                (name === "Microphone"
                  ? audio?.microphone_enabled === false
                  : icon === "camera"
                    ? device.off
                    : name === "Speakers" && audio?.playback_enabled === false);
              const indicator = (
                <strong
                  data-connected={
                    connected === undefined ? "unknown" : String(connected)
                  }
                  data-disabled={disabled}
                >
                  <span className="connection-dot" aria-hidden="true" />
                  <span className="connection-status-text">
                    {name === "Battery" && battery.uncertain
                      ? "Check gauge"
                      : issue
                        ? "Check setup"
                        : (name === "IMU" ||
                              (device.icon === "camera" &&
                                device.usb === true)) &&
                            connected === false
                          ? "No data"
                          : connected === undefined
                            ? "Not checked"
                            : connected
                              ? disabled
                                ? "Off"
                                : "Connected"
                              : "Not connected"}
                  </span>
                </strong>
              );
              return (
                <button
                  type="button"
                  className="hardware-connection"
                  aria-haspopup="dialog"
                  data-audio={isAudio}
                  key={name}
                  data-connected={
                    connected === undefined ? "unknown" : String(connected)
                  }
                  onClick={() =>
                    icon === "battery" ? open("battery") : select(name)
                  }
                >
                  {icon === "battery" ? (
                    <BatteryIcon
                      className="hardware-device-icon"
                      view={battery}
                    />
                  ) : (
                    <Icon className="hardware-device-icon" name={icon} />
                  )}
                  <span className="hardware-device-name">{name}</span>
                  {indicator}
                </button>
              );
            })}
          </div>
          <p className="hardware-note">
            Tap a device for details. Yellow means connected but off.
          </p>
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
      {current && (
        <HardwareInfo
          device={current}
          observationsOff={
            state?.protocol === 1 &&
            state.mode === "idle" &&
            !state.stopping &&
            state.maintenance?.result !== "running"
          }
          audio={audio}
          close={() => select(undefined)}
        />
      )}
      {detail && (
        <SystemDialog
          detail={detail}
          close={() => open(undefined)}
          state={state}
          sys={sys}
        />
      )}
    </>
  );
}
type Challenge = {
  code: string;
  expiresIn: number;
  check?: string;
  expired?: boolean;
};
function RobotCode({
  attempt,
  finish,
  cancel,
}: {
  attempt: Challenge;
  finish: (info: Pair) => void;
  cancel: () => void;
}) {
  const complete = useEffectEvent(finish);
  const [error, fail] = useState("");
  const [busy, wait] = useState(false);
  const [seconds, tick] = useState(attempt.expiresIn);
  const [until] = useState(() => Date.now() + attempt.expiresIn * 1000);
  const { code } = attempt;
  const expired = seconds <= 0;
  useEffect(() => {
    const timer = setInterval(
      () => tick(Math.ceil((until - Date.now()) / 1000)),
      1000,
    );
    return () => clearInterval(timer);
  }, [until]);
  useEffect(() => {
    if (expired) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const result = await call<Challenge>("robotCode", {
          name: "poll",
          code,
        });
        if (!live) return;
        fail("");
        if (result.expired) {
          tick(0);
          return;
        }
        if (result.check) {
          if (!/^[A-F0-9]{6}$/.test(result.check)) throw Error();
          wait(true);
          try {
            const status = await call<Pair>("robotCode", {
              name: "confirm",
              code,
              check: result.check,
            });
            if (status.status !== "claimed") throw Error();
            if (live) complete(status);
          } catch {
            if (live) {
              fail("Could not pair. Cancel and show a new code.");
              wait(false);
            }
          }
          return;
        }
      } catch {
        if (live) fail("Waiting for the pairing server. Check the network.");
      }
      if (live) timer = setTimeout(poll, 750);
    }
    timer = setTimeout(poll, 500);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [code, expired]);
  return (
    <div className="kiosk-pairing">
      {expired ? (
        <p>Code expired. Show a new code to try again.</p>
      ) : (
        <>
          <p>
            {busy
              ? "Connecting…"
              : "Enter this code in Vulcan Studio to grant access."}
          </p>
          <strong>{code.match(/.{4}/g)?.join("-")}</strong>
          <p>
            Expires in {Math.floor(seconds / 60)}:
            {String(seconds % 60).padStart(2, "0")}
          </p>
          {error && <p role="alert">{error}</p>}
        </>
      )}
      <button
        disabled={busy}
        onClick={() => {
          void call("robotCode", { name: "cancel", code }).catch(() => {});
          cancel();
        }}
      >
        {expired ? "Back" : "Cancel"}
      </button>
    </div>
  );
}
type Pair = {
  environment: string;
  portal: string;
  status?: string;
};
export function Pairing({
  developer = false,
  quick = false,
}: {
  developer?: boolean;
  quick?: boolean;
}) {
  const [info, set] = useState<Pair>(),
    [error, fail] = useState(""),
    [busy, wait] = useState(false);
  const [attempt, show] = useState<Challenge>();
  async function start() {
    wait(true);
    fail("");
    try {
      const result = await call<Challenge>("robotCode", { name: "start" });
      if (!result.code) throw Error();
      show(result);
    } catch {
      fail(
        "Could not get a code. Check the network and pairing server, then try again.",
      );
    } finally {
      wait(false);
    }
  }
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
          if (quick && value.status !== "claimed") void start();
        }
      })
      .catch((e) => {
        if (live) fail(String(e));
      });
    return () => {
      live = false;
    };
  }, [quick]);
  return (
    <section className="box registration">
      {!quick && (
        <h2 className="icon-heading">
          <Icon name="cloud" />
          {developer ? "Cloud environment" : "Pair robot"}
        </h2>
      )}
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
          {info?.status === "claimed" ? (
            <p>Paired with {info.portal}</p>
          ) : (
            !quick &&
            !attempt && <p>Show a code to connect this robot to Vulcan.</p>
          )}
          {attempt ? (
            <RobotCode
              attempt={attempt}
              cancel={() => show(undefined)}
              finish={(status) => {
                set(status);
                show(undefined);
              }}
            />
          ) : (
            <>
              <button
                className="primary"
                disabled={busy || !info}
                onClick={start}
              >
                {busy
                  ? "Please wait…"
                  : info?.status === "claimed"
                    ? "Show new code"
                    : "Show pairing code"}
              </button>
              {info?.status === "claimed" && (
                <p>
                  Entering a new code in Studio replaces the current
                  registration.
                </p>
              )}
              {info?.status === "claimed" && (
                <button disabled={busy} onClick={() => run("pair")}>
                  Check connection
                </button>
              )}
            </>
          )}
        </>
      )}
      {error && <p role="alert">{error}</p>}
    </section>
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
