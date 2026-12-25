"use client";

import Link from "next/link";
import { useEffect, useState } from "react";
import { Icon } from "./icon";
import { compactAddress } from "./network-address";
import { NetworkDetails } from "./network-details";
import type { Network } from "./network-settings";
import { call } from "./station";

function securityLabel(value: string) {
  return value && value !== "--" ? value : "Open";
}

function signalLabel(signal: string) {
  return /^\d+$/.test(signal) ? signal + "% signal" : "";
}

function networks(net: Network) {
  const wifi = net.devices.find(
    ([, type, state]) => type === "wifi" && state === "connected",
  );
  // A saved profile can have a different name from the SSID. Older hosts
  // omitted IN-USE, so fall back to an exact match for those hosts only.
  const active =
    net.wifi.find((row) => row[3] === "*") ??
    net.wifi.find((row) => row.length === 3 && row[0] === wifi?.[3]);
  const current = active?.[0] || wifi?.[3];
  const nearby = new Map<string, string[]>();
  for (const row of net.wifi) {
    const [ssid, signal] = row;
    if (!ssid || ssid === current) continue;
    const previous = nearby.get(ssid);
    if (!previous || Number(signal) > Number(previous[1]))
      nearby.set(ssid, row);
  }
  return {
    current,
    active,
    nearby: [...nearby.values()].sort((a, b) => Number(b[1]) - Number(a[1])),
  };
}

export default function WifiPicker({
  onChange,
}: { onChange?: (net: Network) => void } = {}) {
  const [net, setNet] = useState<Network>();
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState("");
  const [selected, select] = useState<string[] | null>(null);
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [visible, setVisible] = useState(false);
  const [showDetails, setShowDetails] = useState(false);

  useEffect(() => {
    let live = true;
    void call<Network>("network")
      .then((data) => {
        if (live) setNet(data);
      })
      .catch((e) => {
        if (live) setError(String(e));
      })
      .finally(() => {
        if (live) setBusy(false);
      });
    return () => {
      live = false;
    };
  }, []);

  function choose(row: string[] | null) {
    setError("");
    select(row);
    setName(row?.[0] ?? "");
    setPassword("");
    setVisible(false);
  }

  async function request(op: "network" | "join" | "radio") {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      const args =
        op === "join"
          ? { name, password }
          : op === "radio"
            ? { name: "on" }
            : {};
      const data = await call<Network>(op, args);
      setNet(data);
      onChange?.(data);
      choose(null);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const feedback = error && (
    <p className="feedback" role="alert">
      {error}
    </p>
  );
  if (selected) {
    const manual = !selected.length;
    return (
      <form
        className="wifi-join"
        onSubmit={(e) => {
          e.preventDefault();
          void request("join");
        }}
      >
        <fieldset disabled={busy}>
          <div className="wifi-heading">
            <button type="button" onClick={() => choose(null)}>
              Back
            </button>
            <strong>{manual ? "Other network" : selected[0]}</strong>
            {!manual && <small>{securityLabel(selected[2])}</small>}
          </div>
          {manual && (
            <label>
              Network name
              <input
                autoComplete="off"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </label>
          )}
          {(manual || securityLabel(selected[2]) !== "Open") && (
            <label>
              Network password
              <div className="input-actions">
                <input
                  aria-label="Network password"
                  type={visible ? "text" : "password"}
                  autoComplete="off"
                  autoCapitalize="none"
                  spellCheck={false}
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                />
                <button
                  type="button"
                  aria-label={
                    visible ? "Hide network password" : "Show network password"
                  }
                  onPointerDown={(e) => e.preventDefault()}
                  onClick={() => setVisible(!visible)}
                >
                  {visible ? "Hide" : "Show"}
                </button>
              </div>
            </label>
          )}
          {feedback}
          <button className="primary" disabled={!name}>
            {busy ? "Connecting…" : "Join network"}
          </button>
        </fieldset>
      </form>
    );
  }

  if (!net && !busy)
    return (
      <>
        {feedback}
        <button onClick={() => void request("network")}>Try again</button>
      </>
    );
  if (showDetails && net)
    return (
      <>
        <div className="wifi-heading">
          <button onClick={() => setShowDetails(false)}>Back</button>
          <h3>Network details</h3>
        </div>
        <NetworkDetails net={net} />
      </>
    );
  const { current, active, nearby } = net
    ? networks(net)
    : { current: null, active: null, nearby: [] };
  const hotspot = net?.hotspot?.active;
  const off = net?.wifiEnabled === false;
  const wired = net?.devices.some(
    ([, type, state]) => type === "ethernet" && state === "connected",
  );
  const details = [
    active && securityLabel(active[2]),
    active && signalLabel(active[1]),
    compactAddress(net?.ip),
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <div className="wifi-picker">
      {net && (
        <button
          className="wifi-current"
          aria-label="View network details"
          onClick={() => setShowDetails(true)}
        >
          <Icon name={wired && !current ? "ethernet" : "network"} />
          <span className="wifi-summary">
            <strong>
              {hotspot
                ? net.hotspot?.ssid || "Robot hotspot"
                : current ||
                  (wired
                    ? "Ethernet"
                    : off
                      ? "Wi-Fi is off"
                      : "Wi-Fi disconnected")}
            </strong>
            {details && <small>{details}</small>}
          </span>
          {hotspot ? (
            <span>Broadcasting</span>
          ) : (
            (current || wired) && (
              <span>
                <Icon name="check" /> Connected
              </span>
            )
          )}
          <Icon name="arrow" />
        </button>
      )}
      {feedback}
      {busy ? (
        <p className="wifi-loading" role="status">
          <span className="update-spinner" />
          Scanning for Wi-Fi…
        </p>
      ) : hotspot ? (
        <p>Turn off the robot hotspot in network settings to join Wi-Fi.</p>
      ) : off ? (
        <button onClick={() => void request("radio")}>Turn on Wi-Fi</button>
      ) : (
        <>
          <div className="wifi-heading">
            <h3>
              Available networks <span>({nearby.length})</span>
            </h3>
            <button
              className="icon-heading"
              onClick={() => void request("network")}
            >
              <Icon name="refresh" />
              Refresh
            </button>
          </div>
          <div
            className="wifi-list"
            role="region"
            aria-label="Available networks"
            tabIndex={0}
          >
            {!nearby.length && <p>No other networks found.</p>}
            {nearby.map((row) => {
              const [ssid, signal, security] = row;
              return (
                <button key={ssid} onClick={() => choose(row)}>
                  <Icon name="network" />
                  <span>{ssid}</span>
                  <small>
                    {[securityLabel(security), signalLabel(signal)]
                      .filter(Boolean)
                      .join(" · ")}
                  </small>
                  <Icon name="arrow" />
                </button>
              );
            })}
          </div>
        </>
      )}
      {net && (
        <div className="wifi-footer">
          {!hotspot && !off && (
            <button disabled={busy} onClick={() => choose([])}>
              Other network
            </button>
          )}
          {!onChange && (
            <Link href="/settings/network/">
              All network settings <Icon name="arrow" />
            </Link>
          )}
        </div>
      )}
    </div>
  );
}
