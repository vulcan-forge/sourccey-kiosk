"use client";
import { useState } from "react";
import { call, usePoll, type System } from "./station";
export default function Settings() {
  const sys = usePoll<System & { username?: string }>("system", 10000);
  const [updated, setUpdated] = useState(false);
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
      setUpdated(true);
      say("Robot account password updated.");
    } catch (e) {
      say(String(e));
    } finally {
      wait(false);
    }
  }
  return (
    <>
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
        {sys?.passwordChanged === false && !updated && (
          <p className="hint">
            If unchanged, the factory password is <code>vulcan</code>. If you
            changed it outside the kiosk, use your current password.
          </p>
        )}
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
