"use client";
import { useEffect, useState } from "react";
import Link from "next/link";
import { Icon } from "./icon";
import { useUpdateStatus } from "./use-update-status";
import {
  busyStates,
  latestStable,
  readyVersion,
  stageLabels,
  stableUpdate,
  type UpdateStatus,
} from "./update-state";
function bytes(value: number) {
  return `${(value / 1048576).toFixed(1)} MB`;
}
function UpdateProgress({ status }: { status: UpdateStatus }) {
  const working = busyStates.has(status.state);
  const failed = ["error", "interrupted", "rolled_back"].includes(status.state);
  const complete = ["installed", "runtime_installed", "up_to_date"].includes(
    status.state,
  );
  const stages =
    status.source === "runtime"
      ? [
          ["repairing_runtime", "Robot runtime"],
          ["runtime_installed", "Ready"],
        ]
      : [
          ["preparing", "Prepare"],
          [
            status.source === "build" ? "building" : "downloading",
            status.source === "build" ? "Build" : "Download",
          ],
          ["verifying", "Verify"],
          ["installing", "Install"],
          ...(status.runtime_enabled ? [["repairing_runtime", "Runtime"]] : []),
          ["restarting", "Restart"],
        ];
  const phase = status.failed_stage || status.state;
  const current = complete
    ? status.restart_required
      ? stages.length - 1
      : stages.length
    : phase === "ready"
      ? 3
      : phase === "checking"
        ? 0
        : stages.findIndex(([key]) => key === phase);
  const total = status.total_bytes;
  const count = status.completed_bytes;
  const measured =
    status.state === "downloading" &&
    typeof total === "number" &&
    total > 0 &&
    typeof count === "number" &&
    Number.isFinite(total) &&
    Number.isFinite(count);
  const percentage = measured
    ? Math.max(0, Math.min(100, (count / total) * 100))
    : undefined;
  return (
    <section
      className={`update-progress ${failed ? "has-error" : complete ? "is-complete" : ""}`}
      aria-label="Update progress"
      aria-busy={working}
    >
      <div className="update-progress-heading">
        <div className="update-symbol">
          {working ? (
            <span className="update-spinner" aria-hidden="true" />
          ) : (
            <Icon name={failed ? "tools" : complete ? "check" : "refresh"} />
          )}
        </div>
        <div>
          <span className="update-eyebrow">
            {status.source === "build"
              ? "Source build"
              : status.source === "runtime"
                ? "Robot runtime"
                : "Release download"}
          </span>
          <h3>
            {status.restart_required
              ? "Restart to finish"
              : stageLabels[status.state] || "Software updates"}
          </h3>
        </div>
        {status.version && (
          <span className="update-version">v{status.version}</span>
        )}
      </div>
      <p role="status" aria-live="polite">
        {status.message}
      </p>
      {working && (
        <div
          className={`update-meter ${measured ? "" : "is-indeterminate"}`}
          role="progressbar"
          aria-label={
            measured ? "Download progress" : stageLabels[status.state]
          }
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={
            percentage === undefined ? undefined : Math.round(percentage)
          }
        >
          <span
            style={
              percentage === undefined ? undefined : { width: `${percentage}%` }
            }
          />
        </div>
      )}
      {measured && (
        <div className="update-transfer">
          <span>
            {bytes(count)} of {bytes(total)}
          </span>
          <strong>{Math.round(percentage!)}%</strong>
        </div>
      )}
      {(working ||
        failed ||
        (complete && status.state !== "up_to_date") ||
        status.state === "ready") && (
        <ol className="update-steps" aria-label="Installation stages">
          {stages.map(([key, label], index) => (
            <li
              key={key}
              className={
                index < current
                  ? "is-done"
                  : index === current
                    ? "is-current"
                    : ""
              }
              aria-current={index === current ? "step" : undefined}
            >
              <span>{index < current ? "✓" : index + 1}</span>
              {label}
            </li>
          ))}
        </ol>
      )}
      {working && (
        <p className="update-footnote">
          {status.state === "building"
            ? "Build time depends on the robot. Progress reflects actual build stages."
            : "Keep the robot powered on. The screen may briefly close during restart."}
        </p>
      )}
      {status.hardware_warning && (
        <p role="alert" className="notice">
          {status.hardware_warning}
        </p>
      )}
      {status.failure && (
        <details className="update-advanced">
          <summary>Failure details</summary>
          <pre className="update-failure">{status.failure}</pre>
        </details>
      )}
      {failed && (
        <p className="update-footnote">
          Completed stages are saved. Check the logs before retrying an
          interrupted installation.
        </p>
      )}
    </section>
  );
}
export function SoftwareUpdates({ expanded = false }: { expanded?: boolean }) {
  const [open, setOpen] = useState(expanded),
    [pending, setPending] = useState(false),
    [actionError, setActionError] = useState("");
  const [queued, setQueued] = useState<{ at: number; previous: string } | null>(
    null,
  );
  const { status, error, refresh } = useUpdateStatus(open);
  const [now, setNow] = useState(0);
  const changed =
    queued &&
    queued.previous !==
      JSON.stringify([status.operation_id, status.state, status.updated_at]);
  const waiting = queued && !changed && now - queued.at < 15000;
  const queueFailed = queued && !changed && now - queued.at >= 15000;
  useEffect(() => {
    if (!queued || changed || queueFailed) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [queued, changed, queueFailed]);
  async function request(
    command:
      | "check_for_update"
      | "install_update"
      | "repair_robot_runtime"
      | "reinstall_kiosk",
  ) {
    if (status.development) return;
    setPending(true);
    setActionError("");
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke(command);
      const at = Date.now();
      setNow(at);
      setQueued({
        at,
        previous: JSON.stringify([
          status.operation_id,
          status.state,
          status.updated_at,
        ]),
      });
      await refresh();
    } catch {
      setActionError(
        "Updates need administrator setup on this kiosk. Check the update logs.",
      );
    } finally {
      setPending(false);
    }
  }
  const working = pending || !!waiting || busyStates.has(status.state);
  const body = (
    <div className="update-content">
      <UpdateProgress status={status} />
      {status.development && (
        <p className="notice">
          Development preview uses the installed robot host. Exit dev mode to
          install updates or repair its runtime.
        </p>
      )}
      {waiting && (
        <p className="notice">Your update request has been queued.</p>
      )}
      {(actionError || error || queueFailed) && (
        <p role="alert" className="notice">
          {actionError ||
            error ||
            "The update service has not reported progress. Check the logs before retrying."}
        </p>
      )}
      <div className="update-packages">
        <section className="control-section">
          <div className="update-card-heading">
            <Icon name="refresh" />
            <h3>Kiosk app</h3>
          </div>
          <p>
            {!readyVersion(status)
              ? "Check for a signed touchscreen update. Robot drivers stay on their current versions."
              : stableUpdate(status)
                ? "Finish driving or maintenance first. Active observations pause during installation and resume with motor actions off."
                : "Preview releases require administrator installation."}
          </p>
          <div className="versions">
            <div>
              <small>Installed</small>
              <p>
                {status.current_version
                  ? `v${status.current_version}`
                  : "Unavailable"}
              </p>
            </div>
            <div>
              <small>Latest stable</small>
              <p>{latestStable(status)}</p>
            </div>
          </div>
          <div className="update-actions">
            <button
              disabled={working || status.development || !status.configured}
              onClick={() => void request("check_for_update")}
            >
              Check for updates
            </button>
            {readyVersion(status) && (
              <button
                className="primary"
                disabled={
                  working ||
                  !!error ||
                  status.development ||
                  !status.configured ||
                  !stableUpdate(status)
                }
                onClick={() => void request("install_update")}
              >
                Install and restart kiosk
              </button>
            )}
          </div>
          {expanded && (
            <details className="update-advanced">
              <summary>Recovery options</summary>
              <p>
                Reinstall the verified current package without changing the
                robot runtime.
              </p>
              <button
                disabled={
                  working ||
                  status.development ||
                  !status.configured ||
                  !status.maintenance_ready
                }
                onClick={() => void request("reinstall_kiosk")}
              >
                Reinstall current kiosk
              </button>
            </details>
          )}
        </section>
        {expanded && (
          <section className="control-section">
            <div className="update-card-heading">
              <Icon name="robot" />
              <h3>Robot runtime</h3>
            </div>
            <p>
              Drivers for the motors, cameras and sensors. Compare the installed
              versions with this release.
            </p>
            <dl className="update-revisions">
              {Object.entries(status.runtime_target || {}).map(
                ([name, revision]) => (
                  <div key={name}>
                    <dt>
                      {name === "protocol_version"
                        ? "Studio protocol"
                        : name === "version"
                          ? "Service version"
                          : "Service"}
                    </dt>
                    <dd>
                      <span>
                        Installed{" "}
                        <code>
                          {status.runtime_installed?.[name] ??
                            "unavailable"}
                        </code>
                      </span>
                      <span>
                        Bundled <code>{revision}</code>
                      </span>
                    </dd>
                  </div>
                ),
              )}
            </dl>
            <p className="hint">
              {status.runtime_target &&
              Object.keys(status.runtime_target).length > 0 &&
              Object.entries(status.runtime_target).every(
                ([k, v]) => status.runtime_installed?.[k] === v,
              )
                ? "Drivers match this release."
                : "Install the bundled runtime to use this release’s drivers."}{" "}
              Motor actions stay off after installation.
            </p>
            <button
              className="primary"
              disabled={
                working ||
                status.development ||
                !status.maintenance_ready ||
                !status.runtime_target
              }
              onClick={() => void request("repair_robot_runtime")}
            >
              Install / repair robot runtime
            </button>
          </section>
        )}
      </div>
      {!status.development && !status.maintenance_ready && expanded && (
        <p className="notice">
          <Icon name="lock" /> Reinstalling the app or repairing the runtime
          requires administrator maintenance mode.
        </p>
      )}
      {expanded && (
        <footer className="update-help">
          <span>
            Source builds started in the terminal appear here automatically.
          </span>
          <Link href="/settings/logs/" prefetch={false}>
            View update logs →
          </Link>
        </footer>
      )}
    </div>
  );
  return expanded ? (
    <section className="update-center" aria-label="Software updates">
      {body}
    </section>
  ) : (
    <details
      className="box"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>Software updates</summary>
      {body}
    </details>
  );
}
