"use client";
import { useEffect, useState, useSyncExternalStore } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { call } from "./station";
import WifiPicker from "./wifi-picker";
import { Modal } from "./modal";
import { compactAddress } from "./network-address";
import { NetworkDetails } from "./network-details";
import { Icon } from "./icon";
const subscribeNative = () => () => {};
export type Network = {
  devices: string[][];
  addresses?: Record<string, { mac: string | null; ips: string[] }>;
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
export default function NetworkSettings() {
  const [net, set] = useState<Network>(),
    [busy, wait] = useState(false),
    [message, say] = useState(""),
    [panel, open] = useState<"wifi" | "wired" | "manage" | "details">(),
    [forget, select] = useState<string[]>(),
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
      select(undefined);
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
      <section className="box" id="network">
        <div className="card-heading">
          <div>
            <h2>Wi-Fi &amp; Ethernet</h2>
            <p>
              {compactAddress(net?.ip) ||
                (net ? "No address assigned" : "Checking connections…")}
            </p>
          </div>
          <button disabled={!enabled || busy} onClick={() => open("details")}>
            Network details
          </button>
          <button
            aria-label="Refresh connections"
            disabled={busy || !native}
            onClick={() => void run("network")}
          >
            <Icon name="refresh" />
          </button>
        </div>
        {(["wifi", "wired"] as const).map((kind) => {
          const wifi = kind === "wifi";
          const device = net?.devices.find(
            (d) => d[1] === (wifi ? "wifi" : "ethernet"),
          );
          const info =
            wifi && net?.hotspot?.active
              ? "Broadcasting robot Wi-Fi"
              : wifi && net?.wifiEnabled === false
                ? "Wi-Fi is off"
                : device?.[2] === "connected"
                  ? device[3] || "Connected"
                  : device?.[2] || (net ? "Not connected" : "Loading…");
          return (
            <button
              className="connection-link"
              key={kind}
              disabled={busy || !native}
              onClick={() => open(kind)}
            >
              <Icon name={wifi ? "network" : "ethernet"} />
              <span>
                <strong>{wifi ? "Wi-Fi" : "Ethernet"}</strong>
                <small>{info}</small>
              </span>
              <Icon name="arrow" />
            </button>
          );
        })}
        <button
          className="connection-link"
          disabled={!enabled || busy}
          onClick={() => open("manage")}
        >
          <Icon name="settings" />
          <span>Saved connections &amp; Wi-Fi radio</span>
          <Icon name="arrow" />
        </button>
      </section>
      {panel && (
        <Modal
          title={
            panel === "wifi"
              ? "Wi-Fi"
              : panel === "wired"
                ? "Ethernet"
                : panel === "details"
                  ? "Network details"
                  : "Manage connections"
          }
          className={
            panel === "wifi"
              ? "system-modal network-modal"
              : "connection-dialog"
          }
          close={() => {
            open(undefined);
            select(undefined);
          }}
        >
          {panel === "details" && net ? (
            <NetworkDetails net={net} />
          ) : panel === "wifi" ? (
            <WifiPicker onChange={set} />
          ) : (
            <fieldset disabled={busy || !enabled}>
              {message && <p role="status">{message}</p>}
              {panel === "manage" && (
                <div className="row control-toggle">
                  <span>Wi-Fi radio</span>
                  <input
                    type="checkbox"
                    role="switch"
                    aria-label="Enable Wi-Fi"
                    checked={net?.wifiEnabled === true}
                    disabled={
                      net?.wifiEnabled === undefined || net.hotspot?.active
                    }
                    onChange={() =>
                      void run("radio", net?.wifiEnabled ? "off" : "on")
                    }
                  />
                </div>
              )}
              {net?.devices
                .filter(
                  (d) => d[1] === (panel === "wired" ? "ethernet" : "wifi"),
                )
                .map(([id, type, state, profile]) => (
                  <div className="row" key={id}>
                    <span>
                      {profile || id} · {state}
                    </span>
                    {state === "connected" ? (
                      <button
                        disabled={type === "wifi" && net.hotspot?.active}
                        onClick={() => void run("disconnect", id)}
                      >
                        Disconnect
                      </button>
                    ) : type === "ethernet" ? (
                      <button onClick={() => void run("ethernet", id)}>
                        Connect Ethernet
                      </button>
                    ) : null}
                  </div>
                ))}
              {panel === "wired" &&
                !net?.devices.some((d) => d[1] === "ethernet") && (
                  <p>No Ethernet interface detected.</p>
                )}
              {panel === "manage" && (
                <>
                  <h3>Saved connections</h3>
                  {!net?.saved.length && <p>No saved connections.</p>}
                  {net?.saved.map(([id, title]) => (
                    <div key={id} className="row">
                      <span>
                        {forget?.[0] === id ? "Forget " + title + "?" : title}
                      </span>
                      <div>
                        {forget?.[0] === id ? (
                          <>
                            <button onClick={() => select(undefined)}>
                              Cancel
                            </button>
                            <button
                              className="danger"
                              onClick={() => void run("forget", id)}
                            >
                              Forget
                            </button>
                          </>
                        ) : (
                          <>
                            <button onClick={() => void run("activate", id)}>
                              Connect
                            </button>
                            <button onClick={() => select([id, title])}>
                              Forget
                            </button>
                          </>
                        )}
                      </div>
                    </div>
                  ))}
                </>
              )}
            </fieldset>
          )}
        </Modal>
      )}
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
                    ? "On — broadcasting " + (net.hotspot.ssid || "robot Wi-Fi")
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
              Robot address: {compactAddress(net.ip) || "No address assigned"}.
              Join this network, then use local discovery.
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
    </>
  );
}
