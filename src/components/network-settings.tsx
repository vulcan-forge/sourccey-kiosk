"use client";
import { useEffect, useState, useSyncExternalStore } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { call } from "./station";
import { Icon } from "./icon";
const subscribeNative = () => () => {};
export type Network = {
  devices: string[][];
  wifi: string[][];
  saved: string[][];
  ip: string;
  wifiEnabled?: boolean;
  hotspot?: {
    active: boolean;
    configured: boolean;
    uuid: string | null;
    ssid: string | null;
    savedSSID: string;
  };
};
export default function NetworkSettings({
  networkOnly = false,
}: {
  networkOnly?: boolean;
}) {
  const [net, set] = useState<Network>(),
    [busy, wait] = useState(false),
    [message, say] = useState(""),
    [ssid, name] = useState(""),
    [password, secret] = useState(""),
    [apSSID, apName] = useState(""),
    [apPassword, apSecret] = useState(""),
    [visible, show] = useState(false);
  const native = useSyncExternalStore(subscribeNative, isTauri, () => false);
  const enabled = !!net && native;
  useEffect(() => {
    let live = true;
    void call<Network>("network")
      .then((value) => {
        if (live) {
          set(value);
          apName(value.hotspot?.savedSSID || "Sourccey");
        }
      })
      .catch((e) => {
        if (live) say(String(e));
      });
    return () => {
      live = false;
    };
  }, []);
  async function run(op: string, name = "", password = "") {
    if (busy) return;
    wait(true);
    say("");
    try {
      const value = await call<Network>(op, { name, password });
      set(value);
      secret("");
      apSecret("");
      show(false);
      say(
        op === "network"
          ? "Network status refreshed."
          : op === "saveHotspot"
            ? "Robot network credentials saved."
            : "Network settings updated.",
      );
    } catch (e) {
      say(String(e));
    } finally {
      wait(false);
    }
  }
  async function reveal() {
    if (visible) {
      show(false);
      return;
    }
    if (!apPassword && net?.hotspot?.configured) {
      wait(true);
      try {
        const value = await call<{ password: string }>("hotspotSecret");
        apSecret(value.password);
      } catch (e) {
        say(String(e));
      } finally {
        wait(false);
      }
    }
    show(true);
  }
  const validAP =
    !!apSSID.trim() &&
    ((apPassword.length >= 8 && apPassword.length <= 63) ||
      (!apPassword && net?.hotspot?.configured));
  return (
    <>
      {message && (
        <p className="feedback" role="status">
          {message}
        </p>
      )}
      {!networkOnly && (
        <section className="box" id="hotspot">
          <h2>Robot Wi-Fi Router</h2>
          <p>
            Broadcast a private Wi-Fi network for nearby controllers. This
            temporarily replaces the robot&apos;s current Wi-Fi connection.
          </p>
          <fieldset disabled={!enabled || busy}>
            <div className="row control-toggle">
              <div>
                <strong>Broadcast Robot Wi-Fi</strong>
                <p>
                  {!net?.hotspot
                    ? "Status unavailable"
                    : net.hotspot.active
                      ? "On — broadcasting " +
                        (net.hotspot.ssid || "robot Wi-Fi")
                      : "Off — using normal Wi-Fi"}
                </p>
              </div>
              <input
                type="checkbox"
                role="switch"
                aria-label="Broadcast Robot Wi-Fi"
                checked={net?.hotspot?.active === true}
                disabled={
                  !net?.hotspot ||
                  busy ||
                  !enabled ||
                  (!net.hotspot.active && !validAP)
                }
                onChange={() =>
                  void run(
                    net?.hotspot?.active ? "wifiMode" : "hotspot",
                    apSSID,
                    apPassword,
                  )
                }
              />
            </div>
            {net?.hotspot?.active && (
              <p className="notice">
                Robot address: {net.ip || "No address assigned"}. Join this
                network, then use local discovery.
              </p>
            )}
            <label>
              Robot Network Name (SSID)
              <input
                autoComplete="off"
                maxLength={32}
                value={apSSID}
                onChange={(e) => apName(e.target.value)}
              />
            </label>
            <label>
              Robot Network Password
              <div className="input-actions">
                <input
                  aria-label="Robot Network Password"
                  type={visible ? "text" : "password"}
                  autoComplete="off"
                  maxLength={63}
                  value={apPassword}
                  placeholder={
                    net?.hotspot?.configured
                      ? "Saved — enter a replacement or show the saved password"
                      : "8–63 characters"
                  }
                  onChange={(e) => apSecret(e.target.value)}
                />
                <button
                  type="button"
                  aria-label={
                    visible
                      ? "Hide robot network password"
                      : "Show robot network password"
                  }
                  onClick={() => void reveal()}
                >
                  {visible ? "Hide" : "Show"}
                </button>
              </div>
            </label>
            <button
              className="green"
              disabled={!validAP}
              onClick={() => void run("saveHotspot", apSSID, apPassword)}
            >
              Save Credentials
            </button>
          </fieldset>
        </section>
      )}
      <section className={networkOnly ? "" : "box"} id="network">
        <div className="card-heading">
          <div>
            <h2>Wi-Fi & Ethernet</h2>
            <p>{net?.ip || "No address available"}</p>
          </div>
          <button
            onClick={() => void run("network")}
            disabled={busy || !native}
            className="icon-heading"
          >
            <Icon name="refresh" />
            Refresh
          </button>
        </div>
        <fieldset disabled={!enabled || busy}>
          <div className="row control-toggle">
            <span>Wi-Fi radio</span>
            <input
              type="checkbox"
              role="switch"
              aria-label="Enable Wi-Fi"
              checked={net?.wifiEnabled === true}
              disabled={net?.wifiEnabled === undefined || !enabled || busy}
              onChange={() =>
                void run("radio", net?.wifiEnabled ? "off" : "on")
              }
            />
          </div>
          {net?.devices
            .filter((d) => ["wifi", "ethernet"].includes(d[1]))
            .map(([id, type, state, profile]) => (
              <div className="row" key={id}>
                <span>
                  {id} · {profile} · {state}
                </span>
                {state === "connected" ? (
                  <button onClick={() => void run("disconnect", id)}>
                    Disconnect
                  </button>
                ) : type === "ethernet" ? (
                  <button onClick={() => void run("ethernet", id)}>
                    Connect Ethernet
                  </button>
                ) : null}
              </div>
            ))}
          <h3>Saved connections</h3>
          {net && !net.saved.length && (
            <p className="hint">No saved connections.</p>
          )}
          {net?.saved.map(([id, title]) => (
            <div className="row" key={id}>
              <span>{title}</span>
              <div>
                <button onClick={() => void run("activate", id)}>
                  Connect
                </button>
                <button
                  className="danger"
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
          {net?.hotspot?.active && (
            <p>Disable Robot Wi-Fi Router to scan and join another network.</p>
          )}
          {net?.wifi
            .filter(
              ([s], i, all) => s && all.findIndex((a) => a[0] === s) === i,
            )
            .map(([s, signal, security]) => (
              <button
                key={s}
                onClick={() => {
                  name(s);
                  secret("");
                }}
              >
                {s} · {signal}% · {security || "Open"}
              </button>
            ))}
          <div className="form-grid">
            <label>
              Network name
              <input
                autoComplete="off"
                value={ssid}
                onChange={(e) => name(e.target.value)}
              />
            </label>
            <label>
              Network password
              <input
                type="password"
                autoComplete="off"
                value={password}
                onChange={(e) => secret(e.target.value)}
              />
            </label>
          </div>
          <button
            className="blue"
            disabled={!ssid || net?.hotspot?.active}
            onClick={() => void run("join", ssid, password)}
          >
            Join network
          </button>
        </fieldset>
      </section>
    </>
  );
}
