"use client";
import { useEffect, useRef, useState } from "react";
import { call, label, usePoll, type State } from "./station";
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
  return (
    <>
      <section className="box">
        <div className="strip session-bar">
          <strong>{label(state)}</strong>
          <button className="stop" onClick={() => run("stop")}>
            Stop session
          </button>
        </div>
        {idle && <p>{state.message}</p>}
        {(!state || idle || state.mode === "observe") && (
          <>
            {(!state || idle) && button("observe")}
            {(!state || idle) && button("local")}
            {button("remote")}
          </>
        )}
        {state?.mode === "local" &&
          state.sample.pid &&
          (session ? (
            <Pad session={session} caps={state.sample.capabilities!} />
          ) : (
            <p>
              Stop this session and start local drive again to take control.
            </p>
          ))}
        {state?.mode === "observe" && (
          <p>Observations are available. Motor actions are disabled.</p>
        )}
        {state?.mode === "remote" && (
          <button onClick={() => run("disarm")}>
            Disable workstation actions
          </button>
        )}
        {state?.mode === "remote" && (
          <p>
            Use only on a trusted robot network. After a command timeout, start
            a new session.
          </p>
        )}
        {error && <p role="alert">{error}</p>}
      </section>
      <section className="box">
        <h2>Arm service</h2>
        <p>Stop the current session before calibration or torque release.</p>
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
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    ref.current?.showModal();
  }, []);
  return (
    <dialog ref={ref} onCancel={cancel}>
      <h2>{title}</h2>
      <p>{message}</p>
      <button onClick={cancel}>Cancel</button>
      <button className="primary" disabled={disabled} onClick={accept}>
        Confirm
      </button>
    </dialog>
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
    [error, fail] = useState(""),
    [active, show] = useState("");
  const seq = useRef(0),
    press = useRef(0),
    timer = useRef<ReturnType<typeof setInterval> | undefined>(undefined);
  useEffect(() => {
    function release() {
      if (timer.current === undefined) return;
      clearInterval(timer.current);
      timer.current = undefined;
      show("");
      void call("drive", {
        session,
        key: "",
        seq: ++seq.current,
        press: press.current,
        speed: 0,
        time: Date.now(),
      }).catch(() => fail("Input interrupted. Stop the session."));
    }
    const events = [
      "pointerup",
      "pointercancel",
      "blur",
      "pagehide",
      "lostpointercapture",
    ];
    for (const event of events) window.addEventListener(event, release);
    document.addEventListener("visibilitychange", release);
    return () => {
      release();
      for (const event of events) window.removeEventListener(event, release);
      document.removeEventListener("visibilitychange", release);
    };
  }, [session]);
  function hold(key: string) {
    if (timer.current !== undefined) return;
    fail("");
    show(key);
    const id = ++press.current;
    function send(begin = false) {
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
          window.dispatchEvent(new Event("pointercancel"));
          fail(
            "Drive interrupted. Release and press again, or restart the session.",
          );
        }
      });
    }
    timer.current = setInterval(() => send(), 90);
    send(true);
  }
  return (
    <>
      <p>Hold a direction to move. Release to stop.</p>
      <div className="pad">
        {[
          ["z", "↶ Turn left"],
          ["w", "↑ Forward"],
          ["x", "↷ Turn right"],
          ["a", "← Left"],
          ["s", "↓ Back"],
          ["d", "→ Right"],
          ["q", "Lift up"],
          ["e", "Lift down"],
        ].map(([key, name]) => (
          <button
            key={key}
            disabled={
              key === "q" || key === "e" ? !caps.lift_ready : !caps.base_ready
            }
            aria-pressed={active === key}
            onContextMenu={(e) => e.preventDefault()}
            onPointerDown={(e) => {
              if (!e.isPrimary || e.button !== 0) return;
              e.currentTarget.setPointerCapture(e.pointerId);
              hold(key);
            }}
          >
            {name}
          </button>
        ))}
      </div>
      <p>Speed</p>
      {["Low", "Medium", "High"].map((name, i) => (
        <button
          key={name}
          disabled={!!active}
          aria-pressed={speed === i}
          onClick={() => setSpeed(i)}
        >
          {name}
        </button>
      ))}
      {error && <p role="alert">{error}</p>}
    </>
  );
}
