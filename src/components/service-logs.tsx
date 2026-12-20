"use client";
import { useEffect, useState } from "react";
import { call } from "./station";
import { Modal } from "./modal";
export default function ServiceLogs() {
  const [confirming, confirm] = useState(false);
  const [cleared, success] = useState(false);
  const [lines, set] = useState(""),
    [busy, wait] = useState(false),
    [error, fail] = useState("");
  async function refresh() {
    wait(true);
    success(false);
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
    confirm(false);
    wait(true);
    fail("");
    try {
      await call("clearLogs");
      set("");
      success(true);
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
      <button className="danger" disabled={busy} onClick={() => confirm(true)}>
        Clear Logs
      </button>
      {confirming && (
        <Modal title="Clear logs?" close={() => confirm(false)}>
          <p className="dialog-description">
            This removes the local log history shown here. Save anything you
            need for troubleshooting first.
          </p>
          <div className="dialog-actions">
            <button onClick={() => confirm(false)}>Cancel</button>
            <button
              className="danger"
              disabled={busy}
              onClick={() => void clear()}
            >
              Clear logs
            </button>
          </div>
        </Modal>
      )}
      {cleared && <p role="status">Logs cleared.</p>}
      {error && <p role="alert">{error}</p>}
      <pre aria-label="Service log output">{lines || "No logs available."}</pre>
    </section>
  );
}
