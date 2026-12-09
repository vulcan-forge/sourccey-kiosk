"use client";
import { useEffect, useState } from "react";
import { call } from "./station";
export default function ServiceLogs() {
  const [lines, set] = useState(""),
    [busy, wait] = useState(false),
    [error, fail] = useState("");
  async function refresh() {
    wait(true);
    fail("");
    try {
      set(await call<string>("logs"));
    } catch (e) {
      fail(String(e));
    } finally {
      wait(false);
    }
  }
  async function clear() {
    if (!window.confirm("Clear local kiosk and runtime logs?")) return;
    wait(true);
    fail("");
    try {
      await call("clearLogs");
      set("");
    } catch (e) {
      fail(String(e));
    } finally {
      wait(false);
    }
  }
  useEffect(() => {
    let live = true;
    void call<string>("logs")
      .then((value) => {
        if (live) set(value);
      })
      .catch((e) => {
        if (live) fail(String(e));
      });
    return () => {
      live = false;
    };
  }, []);
  return (
    <section className="box">
      <h2>All Logs</h2>
      <p>
        Local kiosk journal and robot runtime output. Credentials are redacted.
      </p>
      <button disabled={busy} onClick={() => void refresh()}>
        Refresh
      </button>
      <button className="danger" disabled={busy} onClick={() => void clear()}>
        Clear Logs
      </button>
      {error && <p role="alert">{error}</p>}
      <pre aria-label="Service log output">{lines || "No logs available."}</pre>
    </section>
  );
}
