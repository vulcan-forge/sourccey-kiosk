"use client";

import Image from "next/image";
import Link from "next/link";
import { memo, useEffect, useState } from "react";
import { Icon } from "./icon";
import { Modal } from "./modal";
import { call, usePoll, type State } from "./station";
import "./maintenance.css";

const sections = [
  [
    "calibration",
    "Calibration",
    "Standard → full reset → standard. Replaces saved ranges.",
    true,
  ],
  [
    "arms",
    "Arms and grippers",
    "Move and verify all 12 joints using saved calibration.",
    true,
  ],
  ["lift", "Lift", "Move up and down and check position feedback.", true],
  [
    "wheels",
    "Wheels",
    "Send six drive commands. Watch the wheels to confirm rotation.",
    true,
  ],
  ["imu", "IMU", "Check acceleration readings.", false],
  ["battery", "Battery", "Read pack voltage from the gauge.", false],
  [
    "audio",
    "Audio connections",
    "Detect the microphone and speakers. Use Audio to test sound.",
    false,
  ],
  ["lidar", "LiDAR", "Preview the front scanner’s returns.", false],
  ["cameras", "Cameras", "Preview three front cameras and both wrists.", false],
] as const;
type Section = (typeof sections)[number];
function IndividualTests({
  state,
  disabled,
  select,
}: {
  state?: State;
  disabled: boolean;
  select: (section: Section) => void;
}) {
  const results = state?.qa_results;
  const count = sections.filter(
    ([key]) => results?.[key]?.result === "passed",
  ).length;
  return (
    <details
      className="box qa-steps qa-individual"
      ref={(node) => {
        if (
          node &&
          ["#qa-cameras", "#qa-lidar"].includes(location.hash) &&
          !node.dataset.targeted
        ) {
          node.dataset.targeted = "true";
          node.open = true;
          const target = node.querySelector<HTMLElement>(location.hash);
          target?.scrollIntoView({ block: "center" });
        }
      }}
    >
      <summary>
        Individual tests{" "}
        <small>
          {count} of {sections.length} passed
        </small>
      </summary>
      <p className="hint">
        {state?.qa_sections
          ? "Results reset when the host restarts or a new full QA begins."
          : "Update the robot runtime to run individual tests."}
      </p>
      <ul>
        {sections.map((section) => {
          const [key, title, description] = section;
          const item = results?.[key];
          const result = item?.result ?? "unknown";
          const label = {
            passed: key === "wheels" ? "Commands sent" : "Passed",
            failed: "Failed",
            unknown: "Not tested",
            running: "Running",
            cancelled: "Stopped",
          }[result];
          return (
            <li key={key} id={"qa-" + key}>
              <div>
                <strong>{title}</strong>
                <small data-result={result}>
                  <span aria-hidden="true">
                    {result === "passed" ? (
                      <Icon name="check" />
                    ) : result === "failed" ? (
                      <Icon name="close" />
                    ) : result === "running" ? (
                      "…"
                    ) : result === "cancelled" ? (
                      "■"
                    ) : (
                      "?"
                    )}
                  </span>
                  {label}
                </small>
                <p>{item?.reason || description}</p>
              </div>
              <button
                type="button"
                aria-label={"Test " + title}
                disabled={
                  disabled ||
                  !state?.qa_sections?.includes(key) ||
                  (section[3] &&
                    state.runtime?.implementation === "native" &&
                    !state.untorque_available)
                }
                onClick={() => select(section)}
              >
                Test
              </button>
            </li>
          );
        })}
      </ul>
    </details>
  );
}
type ResetJob = "full" | "qa";
type Job = "calibrate" | ResetJob;
const names = {
  untorque: "Arm torque release",
  calibrate: "Calibration",
  full: "Full calibration",
  qa: "Robot QA",
};

const Pose = memo(function Pose({ src }: { src: string }) {
  return (
    <div className="pose-panel">
      <div className="pose-drawing">
        <Image
          src={src}
          width={640}
          height={720}
          priority
          alt="Front view of Sourccey with each shoulder pan aligned with the arm insert, both arms resting straight down and each gripper in line with its arm."
        />
      </div>
    </div>
  );
});

function ShoulderDetail({ src }: { src: string }) {
  const [open, show] = useState(false);
  return (
    <>
      Align each shoulder pan with the{" "}
      <button className="shoulder-detail" onClick={() => show(true)}>
        arm insert
      </button>
      .
      {open && (
        <Modal
          title="Shoulder alignment from above"
          close={() => show(false)}
          className="pose-detail-modal"
        >
          <div className="pose-detail">
            <Image
              src={src}
              alt="Top view of both shoulder pans aligned with the arm inserts. The dashed lines angle out from the body at 45° on each side."
              width={1280}
              height={520}
            />
            <p>
              Face Sourccey and look down. Line up each shoulder pan with the
              arm insert along the dashed line. Keep the grippers in line with
              the arms.
            </p>
          </div>
        </Modal>
      )}
    </>
  );
}

function Confirm({
  section,
  job,
  close,
  start,
  disabled,
}: {
  job: ResetJob;
  section?: Section;
  close: () => void;
  start: () => void;
  disabled: boolean;
}) {
  const [ready, setReady] = useState(false);
  const full = job === "full";
  const qa = job === "qa";
  const reset = section?.[0] === "calibration";
  return (
    <Modal
      title={
        section
          ? `Test ${section[1]}?`
          : full
            ? "Full calibration · Experts only"
            : "Run robot QA?"
      }
      close={close}
      className="pose-confirm"
    >
      {section ? (
        <p className="pose-warning">
          {section[2]}{" "}
          {reset
            ? "The lift and both arms will move to their limits, one arm at a time."
            : "The robot will move without recalibrating."}
        </p>
      ) : full ? (
        <p className="pose-warning">
          Only use this if you know how to recover a miscalibrated robot. The
          lift moves to its limits. The left arm calibrates first, then the
          right. This overwrites saved ranges.
        </p>
      ) : (
        <>
          <p className="pose-warning">
            <strong>Full reset included.</strong> Standard calibration, full
            reset one arm at a time, then standard calibration again. The last
            pass verifies the pose and keeps the measured ranges.
          </p>
          <p>
            QA moves all joints, grippers and lift, then commands six wheel
            directions. Watch the wheels to verify rotation. It checks the IMU,
            battery, audio connections and LiDAR, then previews all five cameras
            locally.
          </p>
        </>
      )}
      <p>
        Support the arms against dropping when torque releases. Keep hands and
        objects clear. Keep the hardware power cutoff within reach.
      </p>
      <label className="pose-check">
        <input
          type="checkbox"
          checked={ready}
          onChange={(event) => setReady(event.target.checked)}
        />
        {section && !reset
          ? "The robot is posed on a secure stand with wheels and travel paths clear."
          : qa
            ? "I accept the reset. The robot is posed on a secure stand with wheels and travel paths clear."
            : "I understand the reset, the robot is posed and the full travel area is clear."}
      </label>
      <div className="pose-buttons">
        <button onClick={close}>Cancel</button>
        <button
          className="pose-danger"
          disabled={!ready || disabled}
          onClick={start}
        >
          {section ? "Start test" : full ? "Reset and calibrate" : "Start QA"}
        </button>
      </div>
    </Modal>
  );
}

type Preview = { stage?: string; image?: string; points?: [number, number][] };
const emptyFrame: Preview = {};
type Joint = {
  id: number;
  drive_mode: number;
  homing_offset: number;
  range_min: number;
  range_max: number;
};

function CalibrationValues() {
  const [open, setOpen] = useState(false);
  const [values, update] =
    useState<Record<string, { joints?: Record<string, Joint> }>>();
  const [error, fail] = useState(false);
  useEffect(() => {
    if (!open) return;
    let live = true;
    void call<Record<string, { joints?: Record<string, Joint> }>>(
      "calibration",
      { include_values: true },
    )
      .then((data) => {
        if (live) update(data);
      })
      .catch(() => {
        if (live) fail(true);
      });
    return () => {
      live = false;
    };
  }, [open]);
  return (
    <details
      className="box saved-values"
      onToggle={(e) => {
        setOpen(e.currentTarget.open);
        update(undefined);
        fail(false);
      }}
    >
      <summary>Saved calibration values</summary>
      {open &&
        (error ? (
          <p role="alert">Could not read saved calibration.</p>
        ) : !values ? (
          <p>Loading…</p>
        ) : (
          <>
            <p>Saved encoder values in ticks. These are not live positions.</p>
            {["left", "right"].map((side) => {
              const joints = values[side]?.joints;
              return (
                <div key={side}>
                  <h3>{side === "left" ? "Left" : "Right"} arm</h3>
                  {joints ? (
                    <table>
                      <thead>
                        <tr>
                          {["Joint", "ID", "Mode", "Offset", "Min", "Max"].map(
                            (k) => (
                              <th key={k}>{k}</th>
                            ),
                          )}
                        </tr>
                      </thead>
                      <tbody>
                        {Object.entries(joints).map(([joint, m]) => (
                          <tr key={joint}>
                            <th scope="row">{joint.replaceAll("_", " ")}</th>
                            <td>{m.id}</td>
                            <td>{m.drive_mode}</td>
                            <td>{m.homing_offset}</td>
                            <td>{m.range_min}</td>
                            <td>{m.range_max}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  ) : (
                    <p>No complete calibration saved.</p>
                  )}
                </div>
              );
            })}
          </>
        ))}
    </details>
  );
}

// Round caps on tiny, disconnected strokes draw the returns in one SVG node.
// Keep two decimals in viewBox units, well below a pixel on the touchscreen.
function scanPath(points: [number, number][]) {
  let path = "";
  for (const [angle, metres] of points) {
    if (!(metres > 0 && metres <= 5) || !Number.isFinite(angle)) continue;
    const radians = (angle * Math.PI) / 180;
    const x = 20 * metres * Math.sin(radians);
    const y = -20 * metres * Math.cos(radians);
    path += `M${x.toFixed(2)} ${y.toFixed(2)}h.01`;
  }
  return path;
}

const SensorView = memo(function SensorView({
  frame,
  stage,
}: {
  frame: Preview;
  stage: string;
}) {
  if (frame.image)
    return (
      <div className="pose-panel sensor-preview">
        <Image
          unoptimized
          width={240}
          height={180}
          alt={stage}
          src={"data:image/jpeg;base64," + frame.image}
        />
      </div>
    );
  return (
    <div className="pose-panel sensor-preview">
      <svg
        aria-label="LiDAR returns within five metres"
        role="img"
        viewBox="-110 -110 220 220"
      >
        {[20, 40, 60, 80, 100].map((r) => (
          <circle key={r} r={r} fill="none" stroke="#ffffff30" />
        ))}
        <path d="M0 -100V100 M-100 0H100" stroke="#ffffff30" />
        <path d="M0 -6l4 9 -4 -2 -4 2Z" fill="#fb923c" />
        <path
          d={scanPath(frame.points ?? [])}
          fill="none"
          stroke="#5ee6b6"
          strokeWidth={3.4}
          strokeLinecap="round"
        />
      </svg>
      <small>1 metre per ring</small>
    </div>
  );
});

const Activity = memo(
  function Activity({ history }: { history: string[] }) {
    return (
      <ol reversed>
        {history.map((_, i) => {
          const index = history.length - i - 1;
          return <li key={index}>{history[index]}</li>;
        })}
      </ol>
    );
  },
  (a, b) =>
    a.history === b.history ||
    (a.history.length === b.history.length &&
      a.history.every((entry, i) => entry === b.history[i])),
);

export default function MaintenanceGuide({
  qa,
  pose,
  shoulder,
}: {
  qa: boolean;
  pose: string;
  shoulder: string;
}) {
  const state = usePoll<State>("status", 350);
  const [confirm, ask] = useState<{
    job: ResetJob;
    epoch: string;
    section?: Section;
  }>();
  const [session, setSession] = useState("");
  const [error, fail] = useState("");
  const [frame, setFrame] = useState(emptyFrame);
  const [started, track] = useState<string>();

  const [pending, wait] = useState(false);
  const report = state?.maintenance;
  const running = report?.result === "running";
  const watching = state?.mode === "observe";
  const idle = state?.mode === "idle";
  const supported =
    state?.protocol === 1 &&
    state.maintenance_available &&
    (!watching || state.maintenance_handoff);
  const available =
    idle ||
    (watching && state.maintenance_starting) ||
    (watching &&
      state.sample.control?.actions_enabled === false &&
      !state.sample.control.owner);
  const busy = pending || state?.stopping;
  const completed = !!(
    report &&
    !running &&
    state?.epoch !== started &&
    available
  );
  const active = !!session && !completed;
  const canStart = !!(available && supported && !busy && !running && !active);
  const motionAllowed =
    state?.runtime?.implementation !== "native" ||
    state.untorque_available === true;
  const relevant =
    report &&
    (running || (report.job !== "untorque" && qa === (report.job === "qa")));
  const sectionTitle = sections.find(([key]) => key === report?.section)?.[1];
  const title = qa ? "Robot QA" : "Calibration";

  // Only this mounted, visible screen can renew the job it started. A stale
  // window, navigation or loss of IPC cannot resume an interrupted run.
  useEffect(() => {
    if (!session || completed) return;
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
        const next = await call<Preview>("maintenancePulse", { session });
        if (live && qa) {
          // Keep renewing the job even when there is no new preview to paint.
          setFrame((prev) =>
            !next?.points &&
            !prev.points &&
            prev.stage === next?.stage &&
            prev.image === next?.image
              ? prev
              : (next ?? emptyFrame),
          );
        }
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
      if (qa) setFrame(emptyFrame);
      delete document.documentElement.dataset.maintenanceActive;
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("pagehide", end);
      window.removeEventListener("blur", end);
      window.removeEventListener("sourccey:screen-idle", end);
    };
  }, [session, qa, completed]);

  async function run(op: Job | "stop", section?: Section) {
    if (section)
      document.querySelector(".pose-card")?.scrollIntoView({ block: "start" });
    wait(true);
    fail("");
    const epoch = confirm?.epoch ?? state?.epoch;
    ask(undefined);
    setSession("");
    setFrame(emptyFrame);
    if (op !== "stop") track(epoch);
    try {
      const response = await call<{ session?: string }>(
        section ? "qaSection" : op,
        {
          ...(section ? { section: section[0] } : {}),
          epoch,
          ...(op === "stop" && session ? { session } : {}),
          confirmed: true,
          poseReady: op === "calibrate" || op === confirm?.job,
          motionReady: section ? section[3] : op === "qa" || op === "full",
          resetAcknowledged: section
            ? section[0] === "calibration"
            : op === confirm?.job,
        },
      );
      if (op !== "stop" && response.session) setSession(response.session);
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
      : !available && !running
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
        {qa && running && active && (frame.image || frame.points) ? (
          <SensorView frame={frame} stage={frame.stage || report.stage} />
        ) : (
          <Pose src={pose} />
        )}
        <div className="pose-content">
          {running || active ? (
            <>
              <span className="pose-eyebrow">
                {sectionTitle ?? (report ? names[report.job] : title)}
              </span>
              <h3 aria-live="polite">
                {state?.stopping && state.mode !== "observe"
                  ? "Stopping…"
                  : running
                    ? frame.stage || report.stage
                    : "Preparing hardware…"}
              </h3>
              {report?.detail && (
                <p className="sensor-detail">{report.detail}</p>
              )}
              <p>Stay on this screen. Keep clear until all motion stops.</p>
              <button
                className="pose-danger"
                disabled={pending}
                onClick={() => void run("stop")}
              >
                <Icon name="stop" />
                Stop now
              </button>
            </>
          ) : (
            <>
              {relevant && report.result === "passed" ? (
                <h3 className="pose-complete" role="status">
                  {sectionTitle
                    ? sectionTitle + " test complete"
                    : qa
                      ? "QA checks complete"
                      : names[report.job] + " complete"}
                </h3>
              ) : (
                <h3>Match this pose</h3>
              )}
              {qa && relevant && report.result === "passed" && (
                <p>
                  {report.section === "wheels"
                    ? "Commands sent. Verify wheel rotation visually."
                    : report.section
                      ? ""
                      : "Verify wheel rotation and camera views visually."}
                </p>
              )}
              <ol className="pose-steps">
                <li>
                  <ShoulderDetail src={shoulder} />
                </li>
                <li>Both arms resting straight down.</li>
                <li>Align each gripper with its arm.</li>
              </ol>
              {!qa && <p>Support the arms when torque releases. Keep clear.</p>}
              {relevant && report.result !== "passed" && (
                <div className={"pose-result " + report.result} role="status">
                  <strong>
                    {sectionTitle ?? names[report.job]} {report.result}
                  </strong>
                  <p>
                    {report.stage} · {report.error || "Check service logs."}{" "}
                    {(!report.section || report.section === "calibration") &&
                      "Verify calibration before restarting."}
                  </p>
                </div>
              )}
              {blocked && <p className="pose-warning">{blocked}</p>}
              {canStart && !motionAllowed && (
                <p className="pose-warning">
                  Motor maintenance is disabled on this robot.
                  {qa && " Individual sensor tests are available below."}
                </p>
              )}
              <button
                className="primary"
                disabled={!canStart || !motionAllowed}
                onClick={() =>
                  qa
                    ? ask({ job: "qa", epoch: state!.epoch })
                    : void run("calibrate")
                }
              >
                <Icon name={qa ? "play" : "tools"} />
                {qa ? "Run QA" : "Calibrate"}
              </button>
              {!qa && (
                <button
                  className="pose-advanced"
                  disabled={!canStart || !motionAllowed}
                  onClick={() => ask({ job: "full", epoch: state!.epoch })}
                >
                  Advanced <Icon name="arrow" />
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
          section={confirm.section}
          close={() => ask(undefined)}
          start={() => void run(confirm.job, confirm.section)}
          disabled={
            !canStart || !motionAllowed || state?.epoch !== confirm.epoch
          }
        />
      )}

      {!qa && !running && !active && <CalibrationValues />}
      {qa && (
        <IndividualTests
          state={state}
          disabled={!canStart}
          select={(section) =>
            section[3]
              ? ask({ job: "qa", epoch: state!.epoch, section })
              : void run("qa", section)
          }
        />
      )}
      {qa && (
        <div className="box qa-steps">
          <h3>
            {report?.job === "qa" && report.history?.length
              ? "QA activity"
              : "QA sequence"}
          </h3>
          {report?.job === "qa" && report.history?.length ? (
            <Activity history={report.history} />
          ) : (
            <ol className="qa-plan">
              {[
                [
                  "Calibration",
                  "Standard → full reset → standard. Left arm first, then right.",
                ],
                [
                  "Arms and lift",
                  "Check all 12 joints including grippers, then raise and lower the lift.",
                ],
                [
                  "Wheels",
                  "Forward and back, strafe both ways, turn both ways.",
                ],
                [
                  "Sensors and audio",
                  "Check IMU, battery and audio connections. View the live LiDAR scan.",
                ],
                ["Cameras", "Preview the three front cameras and both wrists."],
              ].map(([title, detail], i) => (
                <li key={title}>
                  <span aria-hidden="true">{i + 1}</span>
                  <div>
                    <strong>{title}</strong>
                    <p>{detail}</p>
                  </div>
                </li>
              ))}
            </ol>
          )}
        </div>
      )}
    </section>
  );
}
