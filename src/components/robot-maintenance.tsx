"use client";
import { useState } from "react";
import { call, usePoll, type State } from "./station";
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

export default function RobotMaintenance() {
  const [open, show] = useState(false);
  return (
    <details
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
        <h3>Observation host</h3>
        <p>Stop the host before calibration or maintenance.</p>
        <button disabled={!idle || busy} onClick={() => void run("observe")}>
          Start observations only
        </button>
        <button
          disabled={!state || idle || state.stopping || busy}
          onClick={() => void run("stop")}
        >
          Stop robot host
        </button>
      </div>
      <div className="control-section">
        <h3>Calibration & Arm Torque</h3>
        <CalibrationStatus />
        {(["calibrate", "full", "untorque"] as const).map((op) => (
          <button key={op} disabled={!idle || busy} onClick={() => choose(op)}>
            {jobs[op][0]}
          </button>
        ))}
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
