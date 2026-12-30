"use client";
import { useCallback, useEffect, useRef, useState } from "react";
import { call, Logs, refreshRobotStatus, usePoll, type State } from "./station";
import { robotAccess } from "./connector";
import Link from "next/link";
import { Icon } from "./icon";

export default function Controls() {
  const state = usePoll<State>("status", 500),
    [session, set] = useState(""),
    [error, fail] = useState(""),
    [busy, wait] = useState(false);
  const [selection, select] = useState<{scope:string;parts:string[]}>({scope:"",parts:[]});
  const [target, setTarget] = useState<boolean | null>(null);
  // Only poll at high frequency while confirming an explicit change.
  useEffect(() => {
    if (target === null) return;
    const poll = setInterval(() => void refreshRobotStatus(), 120);
    const deadline = setTimeout(() => {
      setTarget(null);
      fail("State unconfirmed. Check Logs.");
    }, 20000);
    return () => {
      clearInterval(poll);
      clearTimeout(deadline);
    };
  }, [target]);
  useEffect(() => {
    if (target === null || state?.protocol !== 1) return;
    if (
      (state.mode === (target ? "remote" : "observe") &&
        state.sample.control?.actions_enabled === target) ||
      (target && state.mode === "observe" && state.message)
    ) {
      const done = setTimeout(() => setTarget(null), 0);
      return () => clearTimeout(done);
    }
  }, [target, state]);
  async function run(op: "remote" | "disarm") {
    wait(true);
    fail("");
    set("");
    try {
      const reply = await call<{ session?: string }>(op, {
        confirmed: true,
        epoch: state?.epoch,
        ...(op === "remote" && access.profile ? {
          studioBoot: access.profile.boot, studioParts: grants,
        } : {}),
      });
      if (op === "remote") {
        selectParts([]);
        set(reply.session ?? "");
      }
      setTarget(op === "remote");
      void refreshRobotStatus();
    } catch (error) {
      fail(String(error));
    } finally {
      wait(false);
    }
  }
  const actions =
    state?.mode === "remote" && state.sample.control?.actions_enabled === true;
  const accepting = state?.mode === "remote";
  const canEnable =
    state?.protocol === 1 &&
    (state.runtime?.implementation === "native"
      ? state.mode === "observe" &&
        state.sample.control?.actions_enabled === false &&
        !state.sample.control.owner &&
        !Object.keys(state.sample.control.drivers ?? {}).length &&
        state.maintenance?.result !== "running"
      : ["idle", "observe"].includes(state.mode));
  const saved = usePoll<Record<string, { saved: boolean }>>(
    "calibration",
    10000,
  );
  const needsCalibration = ["left", "right"].some(
    (side) =>
      saved?.[side]?.saved === false ||
      (actions && state?.sample.capabilities?.arms?.[side]?.ready === false),
  );
  const access = robotAccess(state?.sample.capabilities, state?.sample.control,
    !!state?.sample.pid && (accepting || state.mode === "observe"));
  const scope = JSON.stringify([state?.epoch, access.profile]);
  const grants = selection.scope === scope ? selection.parts : [];
  function selectParts(parts:string[]) { select({scope,parts}); }
  const owner = state?.sample.control?.owner;
  const workstation = owner === "lan" || owner === "cloud";
  const remoteActive =
    Object.keys(state?.sample.control?.drivers ?? {}).length > 0;
  return (
    <>
      <section className="box robot-controls">
        <div className="robot-action-bar">
          <button
            className={(accepting ? "stop" : "green") + " action-button"}
            disabled={
              busy ||
              target === false || (target === true && !accepting) ||
              ((!canEnable || access.invalid) && !accepting) ||
              state?.stopping
            }
            aria-pressed={actions}
            aria-busy={busy || target !== null || (accepting && !actions)}
            onClick={() => void run(accepting ? "disarm" : "remote")}
          >
            <Icon name={accepting ? "stop" : "play"} />
            {accepting
              ? "Stop Robot"
              : state?.mode === "disarming"
                ? "Stopping Robot…"
                : "Start Robot"}
          </button>
          <Link
            prefetch={false}
            className="calibration-link"
            href="/robot/calibrate/"
          >
            <Icon name="tools" />
            <span>
              Calibrate{needsCalibration && <small>Check calibration</small>}
            </span>
          </Link>
        </div>
        {target !== null && (
          <p role="status">{target ? "Starting…" : "Stopping…"}</p>
        )}
        {state?.message && <p role="status">{state.message}</p>}
        {error && <p role="alert">{error}</p>}
        {state?.sample.capabilities && (
          <div aria-label="Studio access" role="group">
            <strong>Studio access</strong>
            {access.profile && state.mode === "observe" && (
              <fieldset disabled={busy || target !== null || state.sample.control?.studio_enabled === false}>
                <legend>Allow Studio control on next start</legend>
                {state.sample.control?.studio_enabled === false && <p>Studio control is disabled on this host.</p>}
                {access.parts.map(part => (
                  <label key={part} style={{display:"inline-flex",gap:6,padding:10}}>
                    <input type="checkbox" checked={grants.includes(part)}
                      onChange={e => selectParts(e.target.checked ? [...grants,part] : grants.filter(p=>p!==part))}/>
                    {({base:"Base",lift:"Lift",left:"Left arm",right:"Right arm"})[part]}
                  </label>
                ))}
              </fieldset>
            )}
            <p className="hint">
              {access.invalid ? "Unsupported robot profile" : access.parts.map(part =>
                ({base: "Base", lift: "Lift", left: "Left arm", right: "Right arm"})[part]
                + " · " + access.status(part)).join("  /  ")}
            </p>
          </div>
        )}
        <Logs />
      </section>
      {actions && (
        <section
          className="box robot-manual-controls"
          aria-label="Manual robot controls"
        >
          <h2>Controls</h2>
          {workstation ? (
            <p role="status">
              The workstation owns this session. Stop and start actions to
              switch to touchscreen control.
            </p>
          ) : remoteActive ? (
            <p role="status">Remote driver active. Wait for release.</p>
          ) : session && state.sample.capabilities && !access.invalid ? (
            <Pad
              key={session}
              session={session}
              caps={{ ...state.sample.capabilities,
                base_ready: state.sample.capabilities.base_ready && access.parts.includes("base"),
                lift_ready: state.sample.capabilities.lift_ready && access.parts.includes("lift"),
              }}
            />
          ) : (
            <p className="hint">
              Stop and start actions to use touchscreen controls after reopening
              this screen.
            </p>
          )}
        </section>
      )}
    </>
  );
}

function Pad({
  session,
  caps,
}: {
  session: string;
  caps: NonNullable<State["sample"]["capabilities"]>;
}) {
  const [speed, setSpeed] = useState(1),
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
      "sourccey:drive-idle",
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
        "sourccey:drive-idle",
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
