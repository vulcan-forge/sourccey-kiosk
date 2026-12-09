"use client";
import { useCallback, useEffect, useRef, useState } from "react";
import { call, label, usePoll, type State } from "./station";
import { Icon } from "./icon";
import { Modal } from "./modal";
const jobs = {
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
type Operation = Job | "remote" | "observe" | "stop" | "disarm";
export default function Controls() {
  const state = usePoll<State>("status", 500),
    [session, set] = useState(""),
    [error, fail] = useState(""),
    [busy, wait] = useState(false),
    [job, choose] = useState<Job>();
  const idle = state?.protocol === 1 && state.mode === "idle";
  async function run(op: Operation) {
    choose(undefined);
    wait(true);
    fail("");
    set("");
    try {
      const reply = await call<{ session?: string }>(op, {
        confirmed: true,
        epoch: state?.epoch,
      });
      if (op === "remote") set(reply.session ?? "");
    } catch (e) {
      fail(String(e));
    } finally {
      wait(false);
    }
  }
  const viewing =
    !!state?.sample.pid && ["observe", "remote"].includes(state.mode);
  const actions =
    state?.mode === "remote" && state.sample.control?.actions_enabled === true;
  const accepting = state?.mode === "remote";
  const canEnable =
    !!state && state.protocol === 1 && (idle || state.mode === "observe");
  const owner = state?.sample.control?.owner;
  const workstation = owner === "lan" || owner === "cloud";
  return (
    <>
      <section className="box robot-controls">
        <div className="action-header">
          <div>
            <h2 className="icon-heading">
              <Icon name="robot" />
              sourccey
            </h2>

            <span className={"badge" + (actions ? " enabled" : "")}>
              {actions
                ? workstation
                  ? "Workstation control"
                  : owner === "kiosk"
                    ? "Touchscreen control"
                    : "Waiting for commands"
                : label(state)}
            </span>
          </div>
          <button
            className={
              accepting ? "stop action-button" : "primary action-button"
            }
            disabled={busy || (!canEnable && !accepting) || state?.stopping}
            onClick={() => run(accepting ? "disarm" : "remote")}
          >
            {accepting
              ? "Stop actions"
              : state?.mode === "disarming"
                ? "Stopping actions…"
                : "Start accepting actions"}
          </button>
        </div>
        {!actions && (
          <p className="hint">
            {accepting
              ? "Enabling actions. Movement controls become available when the hardware is ready."
              : "Keep the area clear, then start to enable touchscreen and workstation control."}
          </p>
        )}
        <p className="hint">
          {viewing
            ? "Observations are available."
            : "Observations start with the robot host and remain available after stopping actions."}
        </p>
        {actions &&
          (workstation ? (
            <p role="status">
              The workstation owns this session. Stop and start actions to
              switch to touchscreen control.
            </p>
          ) : session && state.sample.capabilities ? (
            <Pad
              key={session}
              session={session}
              caps={state.sample.capabilities}
            />
          ) : (
            <p>
              Stop and start actions to use touchscreen controls after reopening
              this screen.
            </p>
          ))}
        {actions && owner === "kiosk" && (
          <p className="hint">
            The touchscreen owns this session. Stop and start actions to switch
            to workstation control.
          </p>
        )}
        {state?.message && <p role="status">{state.message}</p>}
        {error && <p role="alert">{error}</p>}
      </section>
      <details className="box">
        <summary>Advanced robot settings</summary>
        <div className="control-section">
          <h2>Observation host</h2>
          <p>
            View cameras and sensors with actions disabled. Stop the host before
            calibration or maintenance.
          </p>
          <button disabled={!idle || busy} onClick={() => run("observe")}>
            Start observations only
          </button>
          <button
            disabled={!state || idle || state.stopping || busy}
            onClick={() => run("stop")}
          >
            Stop robot host
          </button>
        </div>
        <div className="control-section">
          <h2 className="icon-heading">
            <Icon name="tools" /> Calibration & Arm Torque
          </h2>
          <CalibrationStatus />
          {(["calibrate", "full", "untorque"] as const).map((op) => (
            <button
              key={op}
              disabled={!idle || busy}
              onClick={() => choose(op)}
            >
              {jobs[op][0]}
            </button>
          ))}
        </div>
      </details>
      {job && (
        <Confirm
          title={jobs[job][0]}
          message={jobs[job][1]}
          cancel={() => choose(undefined)}
          accept={() => run(job)}
          disabled={!idle || busy}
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
      const pressed = event.key.toLowerCase();
      const key =
        (
          {
            arrowup: "w",
            arrowdown: "s",
            arrowleft: "a",
            arrowright: "d",
            pageup: "q",
            pagedown: "e",
          } as Record<string, string>
        )[pressed] ?? pressed;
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
    for (const event of [
      "pointercancel",
      "blur",
      "pagehide",
      "sourccey:screen-idle",
    ])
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
      for (const event of [
        "pointercancel",
        "blur",
        "pagehide",
        "sourccey:screen-idle",
      ])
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
    <div className="manual-controls" ref={root}>
      <p className="hint">
        {mode === "hold"
          ? "Hold to move. Release to stop."
          : "Tap to move; tap again or Stop movement to stop."}
      </p>
      <div className="drive-layout">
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
        <div
          className="axis-controls"
          role="group"
          aria-label="Linear actuator and rotation"
        >
          {button("q", "Lift up")}
          {button("e", "Lift down")}
          {button("z", "↶ Turn left")}
          {button("x", "↷ Turn right")}
        </div>
      </div>
      <details className="drive-options">
        <summary>
          Drive options · {["Slow", "Medium", "Fast"][speed]} ·{" "}
          {mode === "hold" ? "Hold to drive" : "Tap to latch"}
        </summary>
        <p className="hint">
          Use arrow keys or WASD to drive, and Page Up / Page Down or Q / E for
          the linear actuator. Leaving this screen or losing focus stops
          movement.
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
      </details>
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
