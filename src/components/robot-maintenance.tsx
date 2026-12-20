"use client";
import Link from "next/link";
import { useEffect, useState } from "react";
import { call, label, usePoll, type State } from "./station";
import { Modal } from "./modal";

const jobs = {
  untorque: [
    "Release arm torque",
    "Support both arms before releasing torque. They may drop.",
  ],
};
type Job = keyof typeof jobs;

export default function RobotMaintenance() {
  const [open, show] = useState(false);
  useEffect(() => {
    if (location.hash === "#maintenance") {
      const panel = document.querySelector<HTMLDetailsElement>("#maintenance");
      if (panel) {
        panel.open = true;
        panel.scrollIntoView();
      }
    }
  }, []);
  return (
    <details
      id="maintenance"
      className="box"
      onToggle={(event) => show(event.currentTarget.open)}
    >
      <summary>Robot maintenance</summary>
      {open && <Maintenance />}
    </details>
  );
}

function Maintenance() {
  const state = usePoll<State>("status", 500);
  const [busy, wait] = useState(false),
    [error, fail] = useState(""),
    [job, choose] = useState<Job>();
  const idle = state?.protocol === 1 && state.mode === "idle";
  async function run(op: Job | "observe" | "stop") {
    choose(undefined);
    wait(true);
    fail("");
    try {
      await call(op, { confirmed: true, epoch: state?.epoch });
    } catch (error) {
      fail(String(error));
    } finally {
      wait(false);
    }
  }
  return (
    <>
      <div className="control-section">
        <h3>Cameras and sensors</h3>
        <p className="maintenance-state" role="status">
          {state ? label(state) : "Checking robot…"}
        </p>
        <p>
          Start observations to monitor hardware with motor actions off. Stop
          the host before releasing torque or repairing the runtime.
        </p>
        <button disabled={!idle || busy} onClick={() => void run("observe")}>
          Start observations only
        </button>
        <button
          disabled={
            !state ||
            idle ||
            state.stopping ||
            busy ||
            state.maintenance?.result === "running"
          }
          onClick={() => void run("stop")}
        >
          Stop robot host
        </button>
      </div>
      <div className="control-section">
        <h3>Arm calibration and torque</h3>
        <p>
          Open the guide to calibrate. To move the arms by hand, stop the host
          and support both arms before releasing torque.
        </p>
        <CalibrationStatus />
        <Link href="/robot/calibrate/" prefetch={false} className="action">
          Calibration guide
        </Link>
        <button disabled={!idle || busy} onClick={() => choose("untorque")}>
          {jobs.untorque[0]}
        </button>
      </div>
      {error && <p role="alert">{error}</p>}
      {job && (
        <Modal title={jobs[job][0]} close={() => choose(undefined)}>
          <p>{jobs[job][1]}</p>
          <button onClick={() => choose(undefined)}>Cancel</button>
          <button
            className="primary"
            disabled={!idle || busy}
            onClick={() => void run(job)}
          >
            Confirm
          </button>
        </Modal>
      )}
    </>
  );
}

function CalibrationStatus() {
  const saved = usePoll<Record<string, { saved: boolean }>>(
    "calibration",
    15000,
  );
  return (
    <details className="calibration-status">
      <summary>Saved calibration status</summary>
      <p className="hint">
        These results check saved files. The robot checks motors when you enable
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
                : "Missing or incomplete calibration"}
          </strong>
        </div>
      ))}
    </details>
  );
}
