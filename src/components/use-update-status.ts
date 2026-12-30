"use client";
import { useEffect, useState } from "react";
import type { UpdateStatus } from "./update-state";

const initial = {
  status: {
    state: "idle",
    message: "Updates are checked in the background after startup.",
  } as UpdateStatus,
  error: "",
};
const listeners = new Set<(snapshot: typeof initial) => void>();
let snapshot = initial;
let timer: ReturnType<typeof setTimeout> | undefined;
let reading = false;

// The global update notice and Setup share a single native filesystem poll.
function pause() {
  clearTimeout(timer);
}
function schedule(ms: number) {
  pause();
  if (listeners.size && document.documentElement.dataset.screenIdle !== "true")
    timer = setTimeout(refresh, ms);
}
async function refresh() {
  if (reading) return;
  pause();
  reading = true;
  let next;
  try {
    const { isTauri, invoke } = await import("@tauri-apps/api/core");
    const status: UpdateStatus = isTauri()
      ? await invoke("get_update_status")
      : {
          state: "preview",
          message: "Update checks are available on your robot.",
        };
    if (
      !status ||
      typeof status.state !== "string" ||
      typeof status.message !== "string"
    )
      throw Error("Invalid update status");
    next = { status, error: "" };
  } catch {
    next = {
      status: snapshot.status,
      error:
        "Update status is unavailable. Progress will reconnect automatically.",
    };
  }
  reading = false;
  if (!listeners.size) return;
  if (
    next.error !== snapshot.error ||
    JSON.stringify(next.status) !== JSON.stringify(snapshot.status)
  ) {
    snapshot = next;
    listeners.forEach((notify) => notify(snapshot));
  }
  schedule(2000);
}

export function useUpdateStatus(enabled: boolean, delay = 0) {
  const [value, setValue] = useState(initial);
  useEffect(() => {
    if (!enabled) return;
    listeners.add(setValue);
    queueMicrotask(() => {
      if (listeners.has(setValue)) setValue(snapshot);
    });
    if (listeners.size === 1) {
      window.addEventListener("sourccey:screen-idle", pause);
      window.addEventListener("sourccey:screen-awake", refresh);
      schedule(delay);
    } else if (!delay) schedule(0);
    return () => {
      listeners.delete(setValue);
      if (!listeners.size) {
        pause();
        snapshot = initial;
        window.removeEventListener("sourccey:screen-idle", pause);
        window.removeEventListener("sourccey:screen-awake", refresh);
      }
    };
  }, [enabled, delay]);
  return { ...value, refresh };
}
