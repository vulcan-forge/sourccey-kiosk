"use client";

import Image from "next/image";
import Link from "next/link";
import { useEffect, useState } from "react";
import { Icon } from "./icon";
import { Modal } from "./modal";
import { call, usePoll, type State } from "./station";
import "./maintenance.css";

type Job = "calibrate" | "full" | "qa";
const names = {
  calibrate: "Calibration",
  full: "Full calibration",
  qa: "Robot QA",
};

function Pose() {
  return (
    <div className="pose-panel">
      <div className="pose-drawing">
        <Image
          src="/calibration-pose.webp"
          width={640}
          height={720}
          priority
          alt="Front view of Sourccey with shoulder pans aligned with the motor 1 holders, both arms resting straight down and black grippers aligned at 45° with the motor 1 grommet strips."
        />
      </div>
    </div>
  );
}

function ShoulderDetail() {
  const [open, show] = useState(false);
  return (
    <>
      Align shoulder pans with the{" "}
      <button className="shoulder-detail" onClick={() => show(true)}>
        motor 1 strips
      </button>
      .
      {open && (
        <Modal
          title="Shoulder alignment"
          close={() => show(false)}
          className="pose-detail-modal"
        >
          <div className="pose-detail">
            <Image
              src="/shoulder-alignment.webp"
              alt="Top view of the left shoulder pan parallel to the grommet strips on the motor 1 holder."
              width={640}
              height={720}
            />
            <div>
              <h3>View from above</h3>
              <p>
                Line up the shoulder pan with the grommet strips on the motor 1
                holder. Follow the angle of the holder on each side.
              </p>
              <p>
                Rest both arms straight down. Turn each gripper so the line
                across its fingers follows the same 45° angle as the grommet
                strip on that side.
              </p>
            </div>
          </div>
        </Modal>
      )}
    </>
  );
}

function Confirm({
  job,
  close,
  start,
  disabled,
}: {
  job: Job;
  close: () => void;
  start: () => void;
  disabled: boolean;
}) {
  const [ready, setReady] = useState(false);
  const full = job === "full";
  const qa = job === "qa";
  return (
    <Modal
      title={
        full
          ? "Full calibration · Experts only"
          : qa
            ? "Run robot QA?"
            : "Confirm calibration"
      }
      close={close}
      className="pose-confirm"
    >
      {full ? (
        <p className="pose-warning">
          Only use this if you know how to recover a miscalibrated robot. The
          lift and both arms will move to their mechanical limits and overwrite
          the saved ranges.
        </p>
      ) : qa ? (
        <>
          <p className="pose-warning">
            <strong>Full reset included.</strong> After standard calibration,
            both arms and the lift move to their mechanical limits and overwrite
            saved ranges.
          </p>
          <p>
            QA then tests each joint, both grippers, lift travel, every drive
            direction and the IMU. Watch the wheels to verify rotation.
          </p>
        </>
      ) : (
        <p>
          Standard calibration sets both arms from this pose using the packaged
          ranges. Existing lift limits are preserved.
        </p>
      )}
      <p>
        Support the arms against dropping when torque releases. Keep hands and
        objects clear.{" "}
        {job !== "calibrate" && "Keep the hardware power cutoff within reach."}
      </p>
      <label className="pose-check">
        <input
          type="checkbox"
          checked={ready}
          onChange={(event) => setReady(event.target.checked)}
        />
        {qa
          ? "I accept the reset. The robot is posed on a secure stand with wheels and travel paths clear."
          : full
            ? "I understand the reset, the robot is posed and the full travel area is clear."
            : "The arms match the picture and the workspace is clear."}
      </label>
      <div className="pose-buttons">
        <button onClick={close}>Cancel</button>
        <button
          className={full || qa ? "pose-danger" : "primary"}
          disabled={!ready || disabled}
          onClick={start}
        >
          {full ? "Reset and calibrate" : qa ? "Start QA" : "Start calibration"}
        </button>
      </div>
    </Modal>
  );
}

export default function MaintenanceGuide({ qa = false }: { qa?: boolean }) {
  const state = usePoll<State>("status", 350);
  const [confirm, ask] = useState<{ job: Job; epoch: string }>();
  const [session, setSession] = useState("");
  const [error, fail] = useState("");
  const [pending, wait] = useState(false);
  const report = state?.maintenance;
  const running = report?.result === "running";
  const watching = state?.mode === "observe";
  const idle = state?.mode === "idle";
  const supported = state?.protocol === 1 && state.maintenance_available;
  const busy = pending || state?.stopping;
  const canStart = !!(idle && supported && !busy && !running && !session);
  const relevant = report && (running || qa === (report.job === "qa"));
  const title = qa ? "Robot QA" : "Calibration";

  // Only this mounted, visible screen can renew the job it started. A stale
  // window, navigation or loss of IPC cannot resume an interrupted run.
  useEffect(() => {
    if (!session) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    function end() {
      live = false;
      clearTimeout(timer);
      setSession("");
    }
    async function pulse() {
      if (!live || document.hidden) return end();
      try {
        await call("maintenancePulse", { session });
        if (live) timer = setTimeout(pulse, 250);
      } catch {
        if (live) end();
      }
    }
    const visibility = () => {
      if (document.hidden) end();
    };
    document.documentElement.dataset.maintenanceActive = "true";
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("pagehide", end);
    window.addEventListener("blur", end);
    window.addEventListener("sourccey:screen-idle", end);
    void pulse();
    return () => {
      live = false;
      clearTimeout(timer);
      delete document.documentElement.dataset.maintenanceActive;
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("pagehide", end);
      window.removeEventListener("blur", end);
      window.removeEventListener("sourccey:screen-idle", end);
    };
  }, [session]);

  async function run(op: Job | "stop" | "observe") {
    wait(true);
    fail("");
    const epoch = confirm?.epoch ?? state?.epoch;
    ask(undefined);
    if (op === "stop") setSession("");
    try {
      const response = await call<{ session?: string }>(op, {
        epoch,
        ...(op === "stop" && session ? { session } : {}),
        confirmed: true,
        poseReady: !!confirm,
        motionReady: op === "qa" || op === "full",
        resetAcknowledged: confirm?.job === "qa" || confirm?.job === "full",
      });
      if (op !== "stop" && op !== "observe" && response.session)
        setSession(response.session);
    } catch (err) {
      fail(String(err));
    } finally {
      wait(false);
    }
  }

  const blocked = !state
    ? "Robot service unavailable."
    : !supported
      ? "Update the robot runtime to use this screen."
      : watching
        ? "Pause observations before positioning the arms."
        : !idle && !running
          ? "Stop the active robot session first."
          : "";
  return (
    <section className="pose-page">
      <div className="pose-top">
        <h2>{title}</h2>
        {!qa && (
          <Link href="/robot/" prefetch={false}>
            ← Robot
          </Link>
        )}
      </div>
      <div className="pose-card">
        <Pose />
        <div className="pose-content">
          {running || session ? (
            <>
              <span className="pose-eyebrow">
                {report ? names[report.job] : title}
              </span>
              <h3 aria-live="polite">
                {state?.stopping
                  ? "Stopping…"
                  : running
                    ? report.stage
                    : "Preparing hardware…"}
              </h3>
              <p>Stay on this screen. Keep clear until all motion stops.</p>
              <button
                className="pose-danger"
                disabled={busy}
                onClick={() => void run("stop")}
              >
                <Icon name="stop" />
                Stop now
              </button>
            </>
          ) : (
            <>
              <h3>Match this pose</h3>
              <ol className="pose-steps">
                <li>
                  <ShoulderDetail />
                </li>
                <li>Both arms resting straight down.</li>
                <li>Match each gripper to its strip at 45°.</li>
              </ol>
              {qa && (
                <p>
                  Includes a full reset and motion tests. Secure on a stand with
                  all wheels clear.
                </p>
              )}
              {relevant && (
                <div className={"pose-result " + report.result} role="status">
                  <strong>
                    {names[report.job]}{" "}
                    {report.result === "passed"
                      ? qa
                        ? "checks complete"
                        : "complete"
                      : report.result}
                  </strong>
                  {report.result !== "passed" ? (
                    <p>
                      {report.stage} · {report.error || "Check service logs."}{" "}
                      Verify calibration before restarting.
                    </p>
                  ) : (
                    qa && (
                      <p>
                        Verify wheel rotation visually. Drive commands have no
                        encoder feedback.
                      </p>
                    )
                  )}
                </div>
              )}
              {blocked && <p className="pose-warning">{blocked}</p>}
              {watching && supported ? (
                <button
                  className="primary"
                  disabled={busy}
                  onClick={() => void run("stop")}
                >
                  Pause observations
                </button>
              ) : (
                <button
                  className="primary"
                  disabled={!canStart}
                  onClick={() =>
                    ask({ job: qa ? "qa" : "calibrate", epoch: state!.epoch })
                  }
                >
                  <Icon name={qa ? "play" : "tools"} />
                  {qa ? "Run QA" : "Calibrate"}
                </button>
              )}
              {!qa && (
                <button
                  className="pose-advanced"
                  disabled={!canStart}
                  onClick={() => ask({ job: "full", epoch: state!.epoch })}
                >
                  Advanced <Icon name="arrow" />
                </button>
              )}
              {relevant && idle && (
                <button disabled={busy} onClick={() => void run("observe")}>
                  Resume observations
                </button>
              )}
            </>
          )}
          {error && <p role="alert">{error}</p>}
        </div>
      </div>
      {confirm && (
        <Confirm
          job={confirm.job}
          close={() => ask(undefined)}
          start={() => void run(confirm.job)}
          disabled={!canStart || state?.epoch !== confirm.epoch}
        />
      )}
    </section>
  );
}
