"use client";
import { useEffect, useState } from "react";
import { call, usePoll, type System } from "./station";
type Network = {
  devices: string[][];
  wifi: string[][];
  saved: string[][];
  ip: string;
};
export default function Settings() {
  const sys = usePoll<System>("system", 10000);
  const [net, set] = useState<Network>(),
    [busy, wait] = useState(false),
    [msg, say] = useState(""),
    [ssid, name] = useState(""),
    [secret, password] = useState(""),
    [hot, ap] = useState(false),
    [current, old] = useState(""),
    [newPass, change] = useState(""),
    [repeat, confirm] = useState(""),
    [changed, done] = useState(false);
  async function run(op: string, name = "", passwordValue = "") {
    wait(true);
    say("");
    try {
      const result = await call<Network>(op, {
        name,
        password: passwordValue,
        ...(op === "password" ? { current } : {}),
      });
      if (op === "password") {
        done(true);
        old("");
        change("");
        confirm("");
      } else {
        set(result);
        password("");
      }
      say(op === "network" ? "" : "Saved. Check the current device status.");
    } catch (e) {
      say(String(e));
    } finally {
      wait(false);
    }
  }
  useEffect(() => {
    let live = true;
    void call<Network>("network")
      .then((value) => {
        if (live) set(value);
      })
      .catch((e) => {
        if (live) say(String(e));
      });
    return () => {
      live = false;
    };
  }, []);
  return (
    <>
      <div className="feedback" aria-live="polite">
        {busy ? "Working…" : msg}
      </div>
      <section className="box" id="network">
        <h2>Network</h2>
        <p>{net?.ip || "No address available"}</p>
        <fieldset disabled={busy}>
          <button onClick={() => run("network")}>Refresh</button>
          <button onClick={() => run("radio")}>Enable Wi-Fi</button>
          {net?.devices
            .filter((d) => ["wifi", "ethernet"].includes(d[1]))
            .map(([id, type, state, profile]) => (
              <div className="row" key={id}>
                {id} · {profile} · {state}
                {state === "connected" ? (
                  <button onClick={() => run("disconnect", id)}>
                    Disconnect
                  </button>
                ) : type === "ethernet" ? (
                  <button onClick={() => run("ethernet", id)}>
                    Connect Ethernet
                  </button>
                ) : null}
              </div>
            ))}
          <h3>Saved connections</h3>
          {net?.saved.map(([id, title]) => (
            <div className="row" key={id}>
              <span>{title}</span>
              <div>
                <button onClick={() => run("activate", id)}>Connect</button>
                <button
                  onClick={() => {
                    if (window.confirm("Forget " + title + "?"))
                      void run("forget", id);
                  }}
                >
                  Forget
                </button>
              </div>
            </div>
          ))}
          <h3>Nearby Wi-Fi</h3>
          {net?.wifi
            .filter(
              ([s], i, all) => s && all.findIndex((a) => a[0] === s) === i,
            )
            .map(([s, signal, security]) => (
              <button
                key={s}
                onClick={() => {
                  ap(false);
                  name(s);
                  password("");
                }}
              >
                {s} · {signal}% · {security || "Open"}
              </button>
            ))}
          <h3>Connection setup</h3>
          <button
            aria-pressed={!hot}
            onClick={() => {
              ap(false);
              name("");
              password("");
            }}
          >
            Join Wi-Fi
          </button>
          <button
            aria-pressed={hot}
            onClick={() => {
              ap(true);
              name("Sourccey");
              password("");
            }}
          >
            Create hotspot
          </button>
          {hot && (
            <p>
              This switches away from Wi-Fi. Disconnect the hotspot and select a
              saved network to return.
            </p>
          )}
          <label>
            Network name
            <input value={ssid} onChange={(e) => name(e.target.value)} />
          </label>
          <label>
            Network password
            <input
              type="password"
              autoComplete="off"
              value={secret}
              onChange={(e) => password(e.target.value)}
            />
          </label>
          <button
            className="primary"
            disabled={!ssid || (hot && secret.length < 8)}
            onClick={() => run(hot ? "hotspot" : "join", ssid, secret)}
          >
            {hot ? "Start hotspot" : "Join network"}
          </button>
        </fieldset>
      </section>
      <section className="box" id="password">
        <h2>Robot account password</h2>
        <p>
          {changed || sys?.passwordChanged
            ? "Password updated on this kiosk."
            : "Set a private password for the robot account. Use at least 12 characters."}
        </p>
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
          <input
            type="password"
            autoComplete="new-password"
            value={newPass}
            onChange={(e) => change(e.target.value)}
          />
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
        <button
          disabled={
            busy || !current || newPass.length < 12 || newPass !== repeat
          }
          onClick={() => run("password", "", newPass)}
        >
          Change password
        </button>
      </section>
      <details className="box">
        <summary>Installed robot runtime</summary>
        {sys?.runtime
          ? Object.entries(sys.runtime).map(([k, v]) => (
              <p key={k}>
                {k} · {v}
              </p>
            ))
          : "Version unavailable"}
      </details>
      <Keyboard />
    </>
  );
}
function Keyboard() {
  const [field, set] = useState<HTMLInputElement>(),
    [shift, toggle] = useState(false),
    [symbols, switchTo] = useState(false);
  useEffect(() => {
    function focus(e: FocusEvent) {
      const input = e.target instanceof HTMLInputElement ? e.target : undefined;
      set(input);
      if (input)
        requestAnimationFrame(() => input.scrollIntoView({ block: "start" }));
    }
    document.addEventListener("focusin", focus);
    return () => document.removeEventListener("focusin", focus);
  }, []);
  if (!field) return null;
  function type(key: string) {
    if (!field) return;
    const start = field.selectionStart ?? field.value.length,
      end = field.selectionEnd ?? start;
    field.setRangeText(
      key === "⌫" ? "" : key,
      key === "⌫" && start === end ? Math.max(0, start - 1) : start,
      end,
      "end",
    );
    field.dispatchEvent(new Event("input", { bubbles: true }));
  }
  return (
    <div className="keyboard" onPointerDown={(e) => e.preventDefault()}>
      {(symbols
        ? ["1234567890", "!@#$%^&*()", "-_=+[]{}|\\", ":;'\"<>?/~\x60", ",."]
        : ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm.-"]
      ).map((row) => (
        <div key={row}>
          {[...(shift ? row.toUpperCase() : row)].map((key) => (
            <button key={key} onClick={() => type(key)}>
              {key}
            </button>
          ))}
        </div>
      ))}
      <div>
        <button onClick={() => toggle(!shift)}>Shift</button>
        <button onClick={() => switchTo(!symbols)}>
          {symbols ? "ABC" : "#+"}
        </button>
        <button onClick={() => type(" ")}>Space</button>
        <button onClick={() => type("⌫")}>⌫</button>
        <button
          onClick={() => {
            field.blur();
            set(undefined);
          }}
        >
          Done
        </button>
      </div>
    </div>
  );
}
