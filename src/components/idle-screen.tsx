"use client";

import { useEffect, useRef, useState } from "react";

import { readDelay, subscribeDelay } from "./idle-delay";
import { BatteryIcon } from "./battery";
import { batteryFor, usePoll, type State } from "./station";

function RestingBattery() {
  const battery = batteryFor(usePoll<State>("status", 1000));
  return (
    <div
      className="idle-battery"
      aria-label="Battery level"
      style={{ color: battery.color }}
    >
      <BatteryIcon view={battery} />
      {battery.percent === null ? "—" : battery.level}
    </div>
  );
}

const DRIVE_IDLE_MS = 3 * 60_000;
type PowerReply = {
  hardware_dimmed?: boolean;
  restored?: boolean;
  message?: string;
};

export function IdleScreen() {
  const dialog = useRef<HTMLDialogElement>(null);
  const [idle, show] = useState(false);
  const [waking, wait] = useState(false);

  useEffect(() => {
    let asleep = false,
      busy = false,
      live = true,
      lastMove = 0;
    let delay = readDelay() * 60_000;
    let timer: ReturnType<typeof setTimeout>;
    let driveTimer: ReturnType<typeof setTimeout>;
    let queue: Promise<unknown> = Promise.resolve();
    const keys = new Set<string>(),
      pointers = new Set<number>(),
      wakeKeys = new Set<string>();
    function power(dim: boolean): Promise<PowerReply> {
      const pending = queue.then(async () => {
        const { isTauri, invoke } = await import("@tauri-apps/api/core");
        if (!isTauri()) return { hardware_dimmed: false, restored: true };
        return invoke<PowerReply>("set_screen_idle", { idle: dim });
      });
      queue = pending.catch(() => undefined);
      return pending;
    }
    function arm() {
      clearTimeout(timer);
      clearTimeout(driveTimer);
      if (asleep) return;
      if (delay) timer = setTimeout(sleep, delay);
      // A longer display timeout (including Never) must not extend a latched drive.
      driveTimer = setTimeout(() => {
        if (!keys.size && !pointers.size)
          window.dispatchEvent(new Event("sourccey:drive-idle"));
      }, DRIVE_IDLE_MS);
    }
    const unsubscribe = subscribeDelay(() => {
      delay = readDelay() * 60_000;
      arm();
    });
    function sleep() {
      // A physically held direction is active use. A latched command without
      // further input is stopped by screen-idle before the cover is shown.
      if (
        keys.size ||
        pointers.size ||
        document.documentElement.dataset.maintenanceActive === "true" ||
        document.documentElement.dataset.updateActive === "true"
      )
        return arm();
      clearTimeout(driveTimer);
      asleep = true;
      document.documentElement.dataset.screenIdle = "true";
      window.dispatchEvent(new Event("sourccey:screen-idle"));
      window.dispatchEvent(new Event("sourccey:keyboard-close"));
      show(true);
      void power(true)
        .then((reply) => {
          if (live && asleep && !reply.hardware_dimmed)
            console.warn("Hardware dimming unavailable. Screen cover only.");
        })
        .catch((error) => console.warn("Could not dim the backlight.", error));
    }
    async function wake() {
      if (busy) return;
      busy = true;
      wait(true);
      try {
        const reply = await power(false);
        if (reply.restored === false)
          throw Error(reply.message || "Touch to retry restoring brightness.");
        if (!live) return;
        asleep = false;
        delete document.documentElement.dataset.screenIdle;
        window.dispatchEvent(new Event("sourccey:screen-awake"));
        show(false);
        arm();
      } catch (error) {
        console.warn("Could not restore brightness. Touch to retry.", error);
      } finally {
        busy = false;
        if (live) wait(false);
      }
    }
    function pointer(event: PointerEvent) {
      if (asleep) {
        // The modal owns the entire gesture. Wake on click, after release,
        // so a trailing touch/click can never hit a newly exposed drive control.
        event.stopImmediatePropagation();
        return;
      }
      if (event.type === "pointerdown") pointers.add(event.pointerId);
      else pointers.delete(event.pointerId);
      arm();
    }
    function click(event: MouseEvent) {
      if (asleep) {
        event.preventDefault();
        event.stopImmediatePropagation();
        void wake();
      } else arm();
    }
    function key(event: KeyboardEvent) {
      if (asleep || wakeKeys.has(event.code)) {
        event.preventDefault();
        event.stopImmediatePropagation();
        if (event.type === "keydown") {
          wakeKeys.add(event.code);
          if (asleep && !event.repeat) void wake();
        } else wakeKeys.delete(event.code);
        return;
      }
      if (event.type === "keydown") keys.add(event.code);
      else keys.delete(event.code);
      arm();
    }
    function move() {
      const now = performance.now();
      if (!asleep && now - lastMove > 1000) {
        lastMove = now;
        arm();
      }
    }
    function wheel(event: WheelEvent) {
      if (asleep) {
        event.preventDefault();
        event.stopImmediatePropagation();
        void wake();
      } else arm();
    }
    function blur() {
      keys.clear();
      pointers.clear();
      wakeKeys.clear();
      arm();
    }
    for (const event of ["pointerdown", "pointerup", "pointercancel"])
      window.addEventListener(event, pointer as EventListener, true);
    for (const event of ["keydown", "keyup"])
      window.addEventListener(event, key as EventListener, true);
    window.addEventListener("click", click, true);
    window.addEventListener("pointermove", move, true);
    window.addEventListener("wheel", wheel, { capture: true, passive: false });
    window.addEventListener("blur", blur);
    arm();
    return () => {
      live = false;
      unsubscribe();
      clearTimeout(driveTimer);
      clearTimeout(timer);
      delete document.documentElement.dataset.screenIdle;
      for (const event of ["pointerdown", "pointerup", "pointercancel"])
        window.removeEventListener(event, pointer as EventListener, true);
      for (const event of ["keydown", "keyup"])
        window.removeEventListener(event, key as EventListener, true);
      window.removeEventListener("click", click, true);
      window.removeEventListener("pointermove", move, true);
      window.removeEventListener("wheel", wheel, true);
      window.removeEventListener("blur", blur);
      if (asleep) void power(false).catch(() => undefined);
    };
  }, []);

  useEffect(() => {
    const cover = dialog.current;
    if (!idle || !cover) return;
    cover.showModal();
    return () => cover.close();
  }, [idle]);

  return idle ? (
    <dialog
      ref={dialog}
      className="idle-screen"
      aria-label="Screen resting"
      onCancel={(event) => event.preventDefault()}
    >
      <button type="button" disabled={waking}>
        <span>Touch to wake</span>
      </button>
      <RestingBattery />
    </dialog>
  ) : null;
}
