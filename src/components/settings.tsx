"use client";
import { useState, useSyncExternalStore } from "react";
import { call, usePoll, type System } from "./station";
import {
  defaultMinutes,
  delays,
  readDelay,
  saveDelay,
  subscribeDelay,
} from "./idle-delay";

function DisplaySettings() {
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

export default function Settings() {
  const sys = usePoll<System & { username?: string }>("system", 10000);
  const [editing, edit] = useState(false),
    [visible, show] = useState(false),
    [current, old] = useState(""),
    [password, change] = useState(""),
    [repeat, confirm] = useState(""),
    [busy, wait] = useState(false),
    [message, say] = useState("");
  const clear = () => {
    old("");
    change("");
    confirm("");
    show(false);
    edit(false);
  };
  function randomize() {
    const bytes = crypto.getRandomValues(new Uint8Array(24));
    const value = Array.from(
      bytes,
      (n) =>
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!@#$%&*"[
          n % 69
        ],
    ).join("");
    change(value);
    confirm(value);
  }
  async function save() {
    wait(true);
    say("");
    try {
      await call("password", { current, password });
      clear();
      say("Robot account password updated.");
    } catch (e) {
      say(String(e));
    } finally {
      wait(false);
    }
  }
  return (
    <>
      <DisplaySettings />
      <section className="box" id="password">
        <h2>Robot SSH Credentials</h2>
        <p>
          Use this account to connect over SSH. Changing the password also
          changes the local login.
        </p>
        <dl>
          <div className="row">
            <dt>IP Address</dt>
            <dd>{sys?.ip || "Unavailable"}</dd>
          </div>
          <div className="row">
            <dt>Username</dt>
            <dd>{sys?.username || "Unavailable"}</dd>
          </div>
        </dl>
        <div className="row">
          <strong>Password</strong>
          {!editing && (
            <button className="blue" onClick={() => edit(true)}>
              Set New Password
            </button>
          )}
        </div>
        {editing ? (
          <fieldset disabled={busy}>
            <label>
              Current password
              <input
                type="password"
                autoComplete="current-password"
                value={current}
                onChange={(e) => old(e.target.value)}
              />
            </label>
            <label>
              New password
              <div className="input-actions">
                <input
                  type={visible ? "text" : "password"}
                  autoComplete="new-password"
                  value={password}
                  onChange={(e) => change(e.target.value)}
                />
                <button
                  type="button"
                  aria-label={
                    visible ? "Hide SSH password" : "Show SSH password"
                  }
                  onClick={() => show(!visible)}
                >
                  {visible ? "Hide" : "Show"}
                </button>
                <button className="purple" onClick={randomize}>
                  Randomize
                </button>
              </div>
            </label>
            <label>
              Repeat password
              <input
                type="password"
                autoComplete="new-password"
                value={repeat}
                onChange={(e) => confirm(e.target.value)}
              />
            </label>
            <p className="hint">
              Use at least 12 characters. Passwords are never stored in the
              browser.
            </p>
            <button
              className="green"
              disabled={!current || password.length < 12 || password !== repeat}
              onClick={() => void save()}
            >
              Save Password
            </button>
            <button onClick={clear}>Cancel</button>
          </fieldset>
        ) : (
          <p className="hint">
            Set a replacement password for SSH access. The current password is
            never revealed.
          </p>
        )}
        {message && (
          <p role="status" className="feedback">
            {message}
          </p>
        )}
      </section>
    </>
  );
}
