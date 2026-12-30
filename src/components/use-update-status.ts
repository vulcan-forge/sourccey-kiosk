"use client";
import { useCallback, useEffect, useRef, useState } from "react";
import type { UpdateStatus } from "./update-state";
export function useUpdateStatus(enabled: boolean, delay = 0) {
  const [status, setStatus] = useState<UpdateStatus>({
    state: "idle",
    message: "Updates are checked in the background after startup.",
  });
  const [error, setError] = useState("");
  const active = useRef(false),
    reading = useRef(false);
  const previous = useRef("");
  const refresh = useCallback(async () => {
    if (reading.current) return;
    reading.current = true;
    try {
      const { isTauri, invoke } = await import("@tauri-apps/api/core");
      const value: UpdateStatus = isTauri()
        ? await invoke("get_update_status")
        : {
            state: "preview",
            message: "Update checks are available on your robot.",
          };
      if (
        !value ||
        typeof value.state !== "string" ||
        typeof value.message !== "string"
      )
        throw Error("Invalid update status");
      if (active.current) {
        const signature = JSON.stringify(value);
        if (signature !== previous.current) {
          previous.current = signature;
          setStatus(value);
        }
        setError("");
      }
    } catch {
      if (active.current)
        setError(
          "Update status is unavailable. Progress will reconnect automatically.",
        );
    } finally {
      reading.current = false;
    }
  }, []);
  useEffect(() => {
    if (!enabled) return;
    active.current = true;
    const start = setTimeout(() => void refresh(), delay);
    const timer = setInterval(() => void refresh(), 2000);
    return () => {
      active.current = false;
      clearTimeout(start);
      clearInterval(timer);
    };
  }, [enabled, delay, refresh]);
  return { status, error, refresh };
}
