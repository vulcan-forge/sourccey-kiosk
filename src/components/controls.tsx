"use client";
import { useCallback, useEffect, useRef, useState } from "react";
import { call, label, usePoll, type State } from "./station";
import { Icon } from "./icon";
import { Modal } from "./modal";
const jobs = {
  observe: [
    "Start observations",
    "Open cameras and sensors for viewing. Motor actions stay disabled.",
  ],
  remote: [
    "Start workstation control",
    "Allow a workstation on the robot network to control movement. Keep the area clear.",
  ],
  local: [
    "Start local drive",
    "Use the touchscreen to move the base and lift. Workstation control stays off.",
  ],
  calibrate: [
    "Auto calibrate",
    "Apply the packaged arm ranges. Clear the workspace first.",
  ],
  full: [
    "Full calibration",
    "Both arms and the lift will move to their limits and replace the saved ranges. Clear the entire workspace.",
  ],
  untorque: [
    "Release arm torque",
    "Support both arms before releasing torque. They may drop.",
  ],
};
type Job = keyof typeof jobs;
export default function Controls() {
  const state = usePoll<State>("status", 500),
    [session, set] = useState(""),
    [error, fail] = useState(""),
    [busy, wait] = useState(false),
    [job, choose] = useState<Job>();
  const idle = state?.protocol === 1 && state.mode === "idle";
  async function run(op: Job | "stop" | "disarm") {
    choose(undefined);
    wait(true);
    fail("");
    set("");
    try {
      const reply = await call<{ session?: string }>(op, {
        confirmed: true,
        epoch: state?.epoch,
      });
      if (op === "local") set(reply.session ?? "");
    } catch (e) {
      fail(String(e));
    } finally {
      wait(false);
    }
  }
  const button = (op: Job) => (
    <button
      disabled={
        !(idle || (op === "remote" && state?.mode === "observe")) || busy
      }
      onClick={() => choose(op)}
    >
      {jobs[op][0]}
    </button>
  );
  const viewing =
    !!state?.sample.pid && ["observe", "remote"].includes(state.mode);
  const actions =
    state?.mode === "remote" && state.sample.control?.actions_enabled === true;
  const canEnable =
    !!state && state.protocol === 1 && (idle || state.mode === "observe");
  return (
    <>
      <section className="box">
        <div className="strip session-bar">
          <div>
            <h2 className="icon-heading">
              <Icon name="robot" />
              sourccey
            </h2>
            <p className="hint">Robot Type · Sourccey</p>
          </div>
          <span className={"badge" + (actions ? " enabled" : "")}>
            {actions ? "Waiting for commands" : label(state)}
          </span>
          <button
            className="stop"
            disabled={!state || state.mode === "idle" || state.stopping || busy}
            onClick={() => run("stop")}
          >
            <Icon name="stop" style={{ display: "inline", marginRight: 8 }} />
            Stop session
          </button>
        </div>
        <div className="control-section control-toggle">
          <div>
            <h3>Observations</h3>
            <p>View cameras and sensors while motor actions are disabled.</p>
            <span className="hint">
              {viewing
                ? "Observations are available."
                : state?.mode === "local"
                  ? "Local drive is active."
                  : "Observation host is not running."}
            </span>
          </div>
          <input
            type="checkbox"
            role="switch"
            aria-label="Enable observations"
            checked={viewing}
            disabled={
              busy ||
              !state ||
              !["idle", "observe", "remote"].includes(state.mode) ||
              state.stopping
            }
            onChange={() => (viewing ? void run("stop") : choose("observe"))}
          />
        </div>
        <div className="control-section control-toggle">
          <div>
            <h3>Actions & Waiting for Commands</h3>
            <p>
              Allow the connected workstation or Vulcan app to send actions.
              Turning actions off keeps observations available.
            </p>
            <span className="indicator" data-ready={actions}>
              {actions ? "Waiting for commands" : "Actions disabled"}
            </span>
          </div>
          <input
            type="checkbox"
            role="switch"
            aria-label="Accept actions and wait for commands"
            checked={actions}
            disabled={busy || (!canEnable && !actions) || state?.stopping}
            onChange={() => (actions ? void run("disarm") : choose("remote"))}
          />
        </div>
        <div style={{ marginTop: 16 }}>
          {(!state || idle || state.mode === "observe") && (
            <>
              {(!state || idle) && button("observe")}
              {button("remote")}
            </>
          )}
          {actions && (
            <button onClick={() => run("disarm")}>
              Disable workstation actions
            </button>
          )}
        </div>
        {state?.mode === "observe" && (
          <p>Observations are available. Motor actions are disabled.</p>
        )}
        {state?.message && <p role="status">{state.message}</p>}
        {error && <p role="alert">{error}</p>}
      </section>
      <section className="box">
        <h2>Local Drive</h2>
        <p>
          Use the touchscreen to move the base and lift. Stop observations or
          workstation control before starting local drive.
        </p>
        {button("local")}
        {state?.mode === "local" &&
          state.sample.pid &&
          (session ? (
            <Pad session={session} caps={state.sample.capabilities!} />
          ) : (
            <p>
              Stop this session and start local drive again to take control.
            </p>
          ))}
      </section>
      <section className="box">
        <h2 className="icon-heading">
          <Icon name="tools" />
          Calibration & Arm Torque
        </h2>
        <p>Stop the current session before calibration or torque release.</p>
        <CalibrationStatus />
        {button("calibrate")}
        {button("full")}
        {button("untorque")}
      </section>
      {job && (
        <Confirm
          title={jobs[job][0]}
          message={jobs[job][1]}
          cancel={() => choose(undefined)}
          accept={() => run(job)}
          disabled={
            !(idle || (job === "remote" && state?.mode === "observe")) || busy
          }
        />
      )}
    </>
  );
}

function Confirm({
  title,
  message,
  cancel,
  accept,
  disabled,
}: {
  title: string;
  message: string;
  cancel: () => void;
  accept: () => void;
  disabled: boolean;
}) {
  return (
    <Modal title={title} close={cancel}>
      <p>{message}</p>
      <button onClick={cancel}>Cancel</button>
      <button className="primary" disabled={disabled} onClick={accept}>
        Confirm
      </button>
    </Modal>
  );
}

function Pad({
  session,
  caps,
}: {
  session: string;
  caps: NonNullable<State["sample"]["capabilities"]>;
}) {
  const [speed, setSpeed] = useState(0),
    [mode, setMode] = useState<"hold" | "tap">("hold"),
    [active, show] = useState(""),
    [error, fail] = useState("");
  const root = useRef<HTMLDivElement>(null);
  const seq = useRef(0),
    press = useRef(0),
    current = useRef(""),
    timer = useRef<ReturnType<typeof setInterval> | undefined>(undefined);
  const release = useCallback(() => {
    if (timer.current === undefined) return;
    clearInterval(timer.current);
    timer.current = undefined;
    current.current = "";
    show("");
    void call("drive", {
      session,
      key: "",
      seq: ++seq.current,
      press: press.current,
      speed: 0,
      time: Date.now(),
    }).catch(() => fail("Input interrupted. Stop the session."));
  }, [session]);
  const hold = useCallback(
    (key: string) => {
      if (key === current.current) return;
      if (timer.current !== undefined) clearInterval(timer.current);
      current.current = key;
      show(key);
      fail("");
      const id = ++press.current;
      const send = (begin = false) =>
        void call("drive", {
          session,
          key,
          seq: ++seq.current,
          press: id,
          begin,
          speed,
          time: Date.now(),
        }).catch(() => {
          if (id === press.current && timer.current !== undefined) {
            release();
            fail(
              "Drive interrupted. Release and press again, or restart the session.",
            );
          }
        });
      timer.current = setInterval(() => send(), 90);
      send(true);
    },
    [session, speed, release],
  );
  useEffect(() => {
    const keys = new Set<string>();
    const stop = () => {
      keys.clear();
      release();
    };
    const focus = (event: FocusEvent) => {
      if (event.target instanceof Node && !root.current?.contains(event.target))
        stop();
    };
    document.addEventListener("focusin", focus);
    const pointerUp = () => {
      if (mode === "hold") stop();
    };
    const inputKey = (event: KeyboardEvent, down: boolean) => {
      const key = event.key.toLowerCase();
      if (key === "escape") {
        stop();
        return;
      }
      if (
        !["w", "a", "s", "d", "z", "x", "q", "e"].includes(key) ||
        event.repeat
      )
        return;
      const target = event.target;
      if (
        down &&
        target instanceof HTMLElement &&
        (target.matches("input,textarea,select") ||
          target.closest("dialog") ||
          target.isContentEditable)
      )
        return;
      if (
        down &&
        !(key === "q" || key === "e" ? caps.lift_ready : caps.base_ready)
      )
        return;
      event.preventDefault();
      if (down) keys.add(key);
      else keys.delete(key);
      const ordered = ["w", "a", "s", "d"].filter((k) => keys.has(k));
      const next =
        keys.size === 1
          ? [...keys][0]
          : ordered.length === 2 &&
              keys.size === 2 &&
              ["wa", "wd", "sa", "sd"].includes(ordered.join(""))
            ? ordered.join("")
            : "";
      if (next) hold(next);
      else release();
    };
    const down = (e: KeyboardEvent) => inputKey(e, true),
      up = (e: KeyboardEvent) => inputKey(e, false);
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", up);
    window.addEventListener("pointerup", pointerUp);
    for (const event of ["pointercancel", "blur", "pagehide"])
      window.addEventListener(event, stop);
    const visibility = () => {
      if (document.hidden) stop();
    };
    document.addEventListener("visibilitychange", visibility);
    return () => {
      stop();
      document.removeEventListener("focusin", focus);
      window.removeEventListener("keydown", down);
      window.removeEventListener("keyup", up);
      window.removeEventListener("pointerup", pointerUp);
      for (const event of ["pointercancel", "blur", "pagehide"])
        window.removeEventListener(event, stop);
      document.removeEventListener("visibilitychange", visibility);
    };
  }, [mode, hold, release, caps.base_ready, caps.lift_ready]);
  function button(key: string, name: string) {
    return (
      <button
        key={key}
        aria-label={name}
        aria-pressed={active === key}
        disabled={
          key === "q" || key === "e" ? !caps.lift_ready : !caps.base_ready
        }
        onContextMenu={(e) => e.preventDefault()}
        onPointerDown={(e) => {
          if (mode !== "hold" || !e.isPrimary || e.button !== 0) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          hold(key);
        }}
        onLostPointerCapture={() => {
          if (mode === "hold") release();
        }}
        onClick={() => {
          if (mode === "tap") {
            if (current.current === key) release();
            else hold(key);
          }
        }}
        onKeyDown={(e) => {
          if (mode === "hold" && !e.repeat && [" ", "Enter"].includes(e.key)) {
            e.preventDefault();
            hold(key);
          }
        }}
        onKeyUp={(e) => {
          if (mode === "hold" && [" ", "Enter"].includes(e.key)) {
            e.preventDefault();
            release();
          }
        }}
        onBlur={() => {
          if (mode === "hold") release();
        }}
      >
        {name}
      </button>
    );
  }
  return (
    <div className="control-section" ref={root}>
      <h3>Manual Control</h3>
      <p>
        {mode === "hold"
          ? "Hold a direction to move. Release to stop."
          : "Tap a direction to latch it; tap it again or Stop movement to stop."}{" "}
        Leaving this screen or losing focus stops movement.
      </p>
      <div className="speed-options">
        <button
          aria-pressed={mode === "hold"}
          onClick={() => {
            release();
            setMode("hold");
          }}
        >
          Hold to drive
        </button>
        <button
          aria-pressed={mode === "tap"}
          onClick={() => {
            release();
            setMode("tap");
          }}
        >
          Tap to latch
        </button>
      </div>
      <div className="pad">
        {button("wa", "↖ NW")}
        {button("w", "↑ Forward")}
        {button("wd", "↗ NE")}
        {button("a", "← Left")}
        <button className="stop" onClick={release}>
          Stop movement
        </button>
        {button("d", "→ Right")}
        {button("sa", "↙ SW")}
        {button("s", "↓ Back")}
        {button("sd", "↘ SE")}
      </div>
      <div className="form-grid" style={{ marginTop: 8 }}>
        {button("z", "↶ Turn left")}
        {button("x", "↷ Turn right")}
        {button("q", "Lift up")}
        {button("e", "Lift down")}
      </div>
      <h3>Speed</h3>
      <div className="speed-options">
        {["Slow", "Medium", "Fast"].map((name, i) => (
          <button
            key={name}
            disabled={!!active}
            aria-pressed={speed === i}
            onClick={() => setSpeed(i)}
          >
            {name}
          </button>
        ))}
      </div>
      {error && <p role="alert">{error}</p>}
    </div>
  );
}

function CalibrationStatus() {
  const saved = usePoll<Record<string, { saved: boolean }>>(
    "calibration",
    15000,
  );
  return (
    <details style={{ marginBlock: 16 }}>
      <summary>Calibration Configuration</summary>
      <p className="hint">
        Saved files are checked here. Motor readiness is verified when enabling
        actions.
      </p>
      {["left", "right"].map((side) => (
        <div className="row" key={side}>
          <span>{side === "left" ? "Left arm" : "Right arm"}</span>
          <strong>
            {!saved
              ? "Unavailable"
              : saved[side]?.saved
                ? "Calibration saved"
                : "No calibration file found"}
          </strong>
        </div>
      ))}
    </details>
  );
}
