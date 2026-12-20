"use client";
import { useState, useSyncExternalStore } from "react";
import {
  defaultMinutes,
  delays,
  readDelay,
  saveDelay,
  subscribeDelay,
} from "./idle-delay";

export default function PowerSettings() {
  const minutes = useSyncExternalStore(
    subscribeDelay,
    readDelay,
    () => defaultMinutes,
  );
  const [error, setError] = useState(false);
  return (
    <section className="box">
      <div className="idle-preference">
        <div>
          <h2>
            <label htmlFor="idle-delay">Touch to wake</label>
          </h2>
          <p id="delay-hint">Show the dim screen after inactivity.</p>
        </div>
        <select
          id="idle-delay"
          aria-describedby="delay-hint"
          value={minutes}
          onChange={(event) => {
            try {
              saveDelay(Number(event.target.value));
              setError(false);
            } catch {
              setError(true);
            }
          }}
        >
          {delays.map((n) => (
            <option key={n} value={n}>
              {n === 0
                ? "Never"
                : n === 1
                  ? "1 minute"
                  : n === 60
                    ? "1 hour"
                    : n < 60
                      ? n + " minutes"
                      : n / 60 + " hours"}
            </option>
          ))}
        </select>
      </div>
      {error && (
        <p role="alert">Could not save the screen timeout on this kiosk.</p>
      )}
    </section>
  );
}
