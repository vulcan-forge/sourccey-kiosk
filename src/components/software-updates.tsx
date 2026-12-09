"use client";
import { useEffect, useRef, useState } from "react";
type UpdateStatus = {
  state: string;
  message: string;
  version?: string;
  current_version?: string;
  configured?: boolean;
  maintenance_ready?: boolean;
  runtime_installed?: Record<string, string>;
  runtime_target?: Record<string, string>;
};
const initial: UpdateStatus = {
  state: "idle",
  message: "Updates are checked in the background after startup.",
};
export function SoftwareUpdates({ expanded = false }: { expanded?: boolean }) {
  const [open, setOpen] = useState(expanded),
    [status, setStatus] = useState(initial),
    [pending, setPending] = useState(false),
    active = useRef(false);
  async function refresh() {
    const { isTauri, invoke } = await import("@tauri-apps/api/core");
    if (!isTauri()) {
      if (active.current)
        setStatus({
          state: "preview",
          message: "Update checks are available on your robot.",
        });
      return;
    }
    const value = await invoke<UpdateStatus>("get_update_status");
    if (active.current) setStatus(value);
  }
  useEffect(() => {
    if (!open) return;
    active.current = true;
    const read = () =>
      void refresh().catch(() => {
        if (active.current)
          setStatus({
            state: "error",
            message: "Update status is unavailable. Try again later.",
          });
      });
    read();
    const timer = setInterval(read, 2000);
    return () => {
      active.current = false;
      clearInterval(timer);
    };
  }, [open]);
  async function request(
    command:
      | "check_for_update"
      | "install_update"
      | "repair_robot_runtime"
      | "reinstall_kiosk",
  ) {
    setPending(true);
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke(command);
      setStatus({
        ...status,
        state: "requested",
        message: "Your update request has been queued.",
      });
    } catch {
      setStatus({
        ...status,
        state: "error",
        message: "Updates need administrator setup on this kiosk.",
      });
    } finally {
      setPending(false);
    }
  }
  const working =
    pending ||
    [
      "checking",
      "downloading",
      "installing",
      "requested",
      "repairing_runtime",
    ].includes(status.state);
  const body = (
    <>
      <p role="status" aria-live="polite">
        {status.message}
      </p>
      <div className="control-section">
        <h3>Sourccey Kiosk</h3>
        <p>Install a verified prebuilt app update.</p>
        <div className="versions">
          <div>
            <small>Installed</small>
            <p>{status.current_version || "Unavailable"}</p>
          </div>
          <div>
            <small>Release</small>
            <p>{status.version || "Not checked"}</p>
          </div>
        </div>
        <button
          disabled={working || !status.configured}
          onClick={() => void request("check_for_update")}
        >
          Check for updates
        </button>
        {expanded && (
          <button
            disabled={
              working || !status.configured || !status.maintenance_ready
            }
            onClick={() => void request("reinstall_kiosk")}
          >
            Reinstall current kiosk
          </button>
        )}
        {status.state === "ready" && (
          <button
            className="primary"
            disabled={working || !status.maintenance_ready}
            onClick={() => void request("install_update")}
          >
            Install and restart kiosk
          </button>
        )}
      </div>
      {expanded && (
        <div className="control-section">
          <h3>Robot runtime</h3>
          <p>
            Install or repair the tested LeRobot and Sourccey runtime bundled
            with this kiosk release.
          </p>
          <dl>
            {Object.entries(status.runtime_target || {}).map(
              ([name, revision]) => (
                <div className="row" key={name}>
                  <dt>{name}</dt>
                  <dd>
                    <small>
                      Installed{" "}
                      {status.runtime_installed?.[name]?.slice(0, 8) ||
                        "unavailable"}{" "}
                      · Bundled {revision.slice(0, 8)}
                    </small>
                  </dd>
                </div>
              ),
            )}
          </dl>
          <p className="hint">
            Updating the kiosk and installing its runtime are separate
            operations. Runtime installation can take several minutes.
          </p>
          <button
            className="primary"
            disabled={
              working || !status.maintenance_ready || !status.runtime_target
            }
            onClick={() => void request("repair_robot_runtime")}
          >
            Install / repair robot runtime
          </button>
        </div>
      )}
      {!status.maintenance_ready && (expanded || status.state === "ready") && (
        <p className="notice">
          Stop the robot and ask your administrator to enable update maintenance
          mode before installing.
        </p>
      )}
    </>
  );
  return expanded ? (
    <section className="box">
      <h2>Kiosk Setup & Updates</h2>
      {body}
    </section>
  ) : (
    <details className="box" onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>Software updates</summary>
      {body}
    </details>
  );
}
