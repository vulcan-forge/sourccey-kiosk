"use client";

import { useEffect, useRef, useState } from "react";

type UpdateStatus = {
  state: string;
  message: string;
  version?: string;
  current_version?: string;
  configured?: boolean;
  maintenance_ready?: boolean;
};

const initial: UpdateStatus = {
  state: "idle",
  message: "Updates are checked in the background after startup.",
};

export function SoftwareUpdates() {
  const [open, setOpen] = useState(false);
  const [status, setStatus] = useState(initial);
  const [pending, setPending] = useState(false);
  const active = useRef(false);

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
    const refreshSafely = () =>
      void refresh().catch(() => {
        if (active.current)
          setStatus({
            state: "error",
            message: "Update status is unavailable. Try again later.",
          });
      });
    refreshSafely();
    // Only read a local file while this panel is open. Never poll on UI startup.
    const timer = setInterval(refreshSafely, 2000);
    return () => {
      active.current = false;
      clearInterval(timer);
    };
  }, [open]);

  async function request(command: "check_for_update" | "install_update") {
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
    ["checking", "downloading", "installing", "requested"].includes(
      status.state,
    );
  return (
    <details
      className="w-full rounded-xl border border-line px-5"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary className="flex min-h-14 items-center justify-between gap-4 text-sm text-muted select-none">
        Software updates <span aria-hidden="true">+</span>
      </summary>
      <div className="space-y-4 pb-5 text-sm">
        <p role="status" aria-live="polite" className="leading-6 text-muted">
          {status.message}
        </p>
        {status.current_version && (
          <p className="font-mono text-xs text-muted">
            Installed {status.current_version}
            {status.version ? ` · Release ${status.version}` : ""}
          </p>
        )}
        {status.state === "ready" && !status.maintenance_ready && (
          <p className="leading-6 text-muted">
            Stop the robot and ask your administrator to enable update
            maintenance mode before installing.
          </p>
        )}
        <div className="flex flex-wrap gap-3">
          <button
            type="button"
            disabled={working || !status.configured}
            onClick={() => void request("check_for_update")}
            className="min-h-12 rounded-lg border border-line px-5 disabled:cursor-not-allowed disabled:opacity-50"
          >
            Check for updates
          </button>
          {status.state === "ready" && (
            <button
              type="button"
              disabled={working || !status.maintenance_ready}
              onClick={() => void request("install_update")}
              className="min-h-12 rounded-lg bg-accent px-5 font-medium text-canvas disabled:cursor-not-allowed disabled:opacity-50"
            >
              Install and restart kiosk
            </button>
          )}
        </div>
      </div>
    </details>
  );
}
