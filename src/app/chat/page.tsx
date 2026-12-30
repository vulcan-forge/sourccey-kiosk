"use client";
import manifest from "../../../package.json";
import Link from "next/link";
import { useState, useEffect, useRef } from "react";
import { Icon } from "@/components/icon";
import { Modal } from "@/components/modal";
import Pairing from "@/components/pairing";
import {
  call,
  label,
  usePoll,
  batteryFor,
  type State,
} from "@/components/station";
import "./chat.css";

const tabs = {
  status: "Status",
  cameras: "Cameras",
  lidar: "LiDAR",
  drive: "Full controls",
  images: "Images",
  qa: "QA",
  calibration: "Calibration",
};
type Tab = keyof typeof tabs;
type Display = {
  agent?: boolean;
  panel?: string;
  answer?: string;
  id?: string;
};
function localCommand(text: string): Tab | undefined {
  const target = text
    .toLowerCase()
    .trim()
    .replace(/^(please |can you )/, "")
    .replace(/^(open|show|check|test|run) (me )?(the )?/, "")
    .replace(/[?.!]+$/, "");
  if (/^(battery|robot status)$/.test(target)) return "status";
  if (/^(all cameras|camera|left wrist|right wrist)$/.test(target))
    return "cameras";
  if (target === "controls") return "drive";
  if (target === "calibrate") return "calibration";
  return (Object.keys(tabs) as Tab[]).find(
    (k) => target === k || target === tabs[k].toLowerCase(),
  );
}
function Details({ view, state }: { view: Tab; state?: State }) {
  const saved = usePoll<Record<string, { saved: boolean }>>(
    "calibration",
    10000,
  );
  const result = state?.qa_results;
  const ready = (value?: boolean | null) =>
    value == null ? "Unknown" : value ? "Ready" : "Check";
  const cameras = Object.entries(state?.sample.cameras || {});
  return (
    <div className="touch-data">
      {view === "status" && (
        <>
          <p>{label(state)}</p>
          <p>Battery · {batteryFor(state).level}</p>
          <p>Control · {state?.sample.control?.owner || "No reported owner"}</p>
          <Link href="/settings/logs/" prefetch={false}>
            Service logs
          </Link>
        </>
      )}
      {view === "drive" && (
        <>
          <p>{label(state)}</p>
          <Link href="/robot/" prefetch={false}>
            Open full controls
          </Link>
        </>
      )}
      {(view === "images" || view === "cameras") && (
        <>
          {cameras.length ? (
            cameras.map(([key, ok]) => (
              <p key={key}>
                {key.replaceAll("_", " ")} · {ready(ok)}
              </p>
            ))
          ) : (
            <p>No camera readings available.</p>
          )}
          <p>Use the individual camera test for image previews.</p>
          <Link href="/settings/qa/#qa-cameras" prefetch={false}>
            View camera test
          </Link>
        </>
      )}
      {view === "lidar" && (
        <>
          <p>Front scanner · {ready(state?.sample.lidar)}</p>
          <Link href="/settings/qa/#qa-lidar" prefetch={false}>
            View LiDAR test
          </Link>
        </>
      )}
      {view === "qa" && (
        <>
          {Object.entries(result || {}).map(([key, test]) => (
            <p key={key}>
              {key} · {test.result}
            </p>
          ))}
          <Link href="/settings/qa/" prefetch={false}>
            Open supervised QA
          </Link>
        </>
      )}
      {view === "calibration" && (
        <>
          {["left", "right"].map((side) => (
            <p key={side}>
              {side} arm ·{" "}
              {saved?.[side]
                ? saved[side].saved
                  ? "Calibration saved"
                  : "Calibration missing"
                : "Unknown"}
            </p>
          ))}
          <Link href="/robot/calibrate/" prefetch={false}>
            Open guided calibration
          </Link>
        </>
      )}
    </div>
  );
}
export default function Chat() {
  const state = usePoll<State>("status", 1000);
  const [found, setFound] = useState(false);
  const [connected, connect] = useState(false);
  const [busy, wait] = useState(false);
  const [view, open] = useState<Tab>();
  const [pairing, pair] = useState(false);
  const [linked, link] = useState(false);
  const [agent, setAgent] = useState(false);
  const [draft, write] = useState("");
  const [pending, setPending] = useState("");
  const [messages, add] = useState<{ from: string; text: string }[]>([]);
  const [error, fail] = useState("");
  const bottom = useRef<HTMLDivElement>(null);
  const usable = state?.protocol === 1;
  useEffect(() => {
    bottom.current?.scrollIntoView({ block: "nearest" });
  }, [messages]);
  useEffect(() => {
    if (!connected || !linked || !usable || pairing) return;
    let live = true;
    const deadline = Date.now() + 420000;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const reply = await call<Display>("robotDisplay", {
          name: "poll",
          id: pending,
        });
        if (!live) return;
        setAgent(reply.agent === true);
        if (reply.panel === "chat") open(undefined);
        else if (reply.panel && Object.hasOwn(tabs, reply.panel))
          open(reply.panel as Tab);
        if (pending && reply.answer) {
          add((m) => [
            ...m.slice(-47),
            { from: "Vulcan", text: reply.answer! },
          ]);
          setPending("");
          return;
        }
      } catch {
        if (live) setAgent(false);
      }
      if (!live) return;
      if (pending && Date.now() > deadline) {
        setPending("");
        fail("Message expired. Try again.");
        return;
      }
      timer = setTimeout(poll, 3000);
    }
    void poll();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [connected, linked, usable, pairing, pending]);
  async function discover() {
    wait(true);
    fail("");
    try {
      const robot = await call<State>("status");
      if (robot.protocol !== 1) throw Error();
      setFound(true);
    } catch {
      fail(
        "Local robot service unavailable. Check Developer Settings and retry.",
      );
    } finally {
      wait(false);
    }
  }
  async function enable() {
    fail("");
    try {
      const data = await call<{ status?: string }>("pairStatus");
      if (data.status === "claimed") {
        link(true);
        return;
      }
    } catch {
      /* Pairing screen shows service errors. */
    }
    pair(true);
  }
  async function submit() {
    const text = draft.trim();
    if (!text || busy) return;
    fail("");
    const target = localCommand(text);
    if (target) {
      open(target);
      write("");
      return;
    }
    if (!agent) {
      await enable();
      return;
    }
    if (pending) return;
    wait(true);
    try {
      const reply = await call<Display>("robotDisplay", { name: "ask", text });
      if (!reply.id) throw Error();
      add((m) => [...m.slice(-47), { from: "You", text }]);
      setPending(reply.id);
      write("");
    } catch {
      fail("Could not send. Check the paired Vulcan workspace.");
    } finally {
      wait(false);
    }
  }
  return (
    <section className="touch-workspace">
      <header>
        {connected && (
          <button className="touch-selected" onClick={() => open("status")}>
            <Icon name="robot" />
            Sourccey <small>{usable ? "Connected" : "Offline"}</small>
          </button>
        )}
        <div />
        {connected && (
          <button
            aria-label="Show robot details"
            onClick={() => open("status")}
          >
            <Icon name="tools" />
          </button>
        )}
        <button
          className="touch-account"
          aria-label="Vulcan account and pairing"
          onClick={() => pair(true)}
        >
          <Icon name="account" />
        </button>
      </header>
      {!connected ? (
        <section className="box touch-discover">
          <h1>Connect a robot</h1>
          {found && <p>Sourccey · v{manifest.version}</p>}
          <button
            disabled={busy}
            className="primary"
            onClick={() => (found ? connect(true) : void discover())}
          >
            {busy ? "Checking…" : found ? "Connect" : "Discover robots"}
            <Icon name="arrow" />
          </button>
        </section>
      ) : (
        <>
          <div className="touch-thread" role="log">
            {messages.map((m, i) => (
              <p key={i}>
                <strong>{m.from}</strong>
                {m.text}
              </p>
            ))}
            {pending && <p>Waiting for approval and a reply in Vulcan…</p>}
            <div ref={bottom} />
          </div>
          {linked && !agent && (
            <p role="status">
              In the paired Vulcan app, select this robot and connect an agent.
            </p>
          )}
          <form
            className="box touch-compose"
            onSubmit={(e) => {
              e.preventDefault();
              void submit();
            }}
          >
            <input
              aria-label="Message your robot"
              placeholder={
                agent
                  ? "Ask the paired agent…"
                  : "Ask for status, cameras or controls…"
              }
              maxLength={500}
              autoComplete="off"
              value={draft}
              onChange={(e) => write(e.target.value)}
            />
            <div>
              {!linked ? (
                <button type="button" onClick={() => void enable()}>
                  Connect an agent
                </button>
              ) : (
                <button
                  type="button"
                  disabled={!!pending}
                  onClick={() => {
                    link(false);
                    setAgent(false);
                  }}
                >
                  Disconnect agent
                </button>
              )}
              <button
                type="submit"
                disabled={!draft.trim() || busy || !!pending || !usable}
                className="primary"
              >
                {agent ? "Send" : "Open"}
              </button>
            </div>
          </form>
        </>
      )}
      {error && <p role="alert">{error}</p>}
      {view && (
        <Modal
          title={"Sourccey · v" + manifest.version}
          className="touch-inspector"
          close={() => open(undefined)}
        >
          <select
            aria-label="Robot section"
            value={view}
            onChange={(e) => open(e.target.value as Tab)}
          >
            {(Object.keys(tabs) as Tab[]).map((key) => (
              <option key={key} value={key}>
                {tabs[key]}
              </option>
            ))}
          </select>
          <Details view={view} state={state} />
          <button
            disabled={!!pending}
            onClick={() => {
              open(undefined);
              connect(false);
              link(false);
              setAgent(false);
              setFound(false);
              write("");
              add([]);
            }}
          >
            Disconnect chat
          </button>
        </Modal>
      )}
      {pairing && (
        <Modal title="Vulcan account" close={() => pair(false)}>
          <p>
            Sign in or create an account in the Vulcan app. Pair this robot
            there to use its agent.
          </p>
          <Pairing />
        </Modal>
      )}
    </section>
  );
}
