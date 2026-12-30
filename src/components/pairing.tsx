"use client";
import { isTauri } from "@tauri-apps/api/core";
import { useEffect, useEffectEvent, useState } from "react";
import { Icon } from "./icon";
import { call } from "./station";

type Challenge = {
  code: string;
  expiresIn: number;
  check?: string;
  expired?: boolean;
};
function RobotCode({
  attempt,
  finish,
  cancel,
}: {
  attempt: Challenge;
  finish: (info: Pair) => void;
  cancel: () => void;
}) {
  const complete = useEffectEvent(finish);
  const [error, fail] = useState("");
  const [busy, wait] = useState(false);
  const [seconds, tick] = useState(attempt.expiresIn);
  const [until] = useState(() => Date.now() + attempt.expiresIn * 1000);
  const { code } = attempt;
  const expired = seconds <= 0;
  useEffect(() => {
    if (expired) return;
    const timer = setInterval(
      () => tick(Math.ceil((until - Date.now()) / 1000)),
      1000,
    );
    return () => clearInterval(timer);
  }, [until, expired]);
  useEffect(() => {
    if (expired) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const result = await call<Challenge>("robotCode", {
          name: "poll",
          code,
        });
        if (!live) return;
        fail("");
        if (result.expired) {
          tick(0);
          return;
        }
        if (result.check) {
          if (!/^[A-F0-9]{6}$/.test(result.check)) throw Error();
          wait(true);
          try {
            const status = await call<Pair>("robotCode", {
              name: "confirm",
              code,
              check: result.check,
            });
            if (status.status !== "claimed") throw Error();
            if (live) complete(status);
          } catch {
            if (live) {
              fail("Could not pair. Cancel and show a new code.");
              wait(false);
            }
          }
          return;
        }
      } catch {
        if (live) fail("Waiting for the pairing server. Check the network.");
      }
      if (live) timer = setTimeout(poll, 750);
    }
    timer = setTimeout(poll, 500);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [code, expired]);
  return (
    <div className="kiosk-pairing">
      {expired ? (
        <p>Code expired. Show a new code to try again.</p>
      ) : (
        <>
          <p>
            {busy
              ? "Connecting…"
              : "Enter this code in Vulcan Studio to grant access."}
          </p>
          <strong>{code.match(/.{4}/g)?.join("-")}</strong>
          <p>
            Expires in {Math.floor(seconds / 60)}:
            {String(seconds % 60).padStart(2, "0")}
          </p>
          {error && <p role="alert">{error}</p>}
        </>
      )}
      <button
        disabled={busy}
        onClick={() => {
          void call("robotCode", { name: "cancel", code }).catch(() => {});
          cancel();
        }}
      >
        {expired ? "Back" : "Cancel"}
      </button>
    </div>
  );
}
type Pair = {
  environment: string;
  portal: string;
  status?: string;
};
export default function Pairing({
  developer = false,
  quick = false,
}: {
  developer?: boolean;
  quick?: boolean;
}) {
  const [info, set] = useState<Pair>(),
    [error, fail] = useState(""),
    [busy, wait] = useState(false);
  const [attempt, show] = useState<Challenge>();
  async function start() {
    wait(true);
    fail("");
    try {
      const result = await call<Challenge>("robotCode", { name: "start" });
      if (!result.code) throw Error();
      show(result);
    } catch {
      fail(
        "Could not get a code. Check the network and pairing server, then try again.",
      );
    } finally {
      wait(false);
    }
  }
  async function run(op: string, name = "") {
    wait(true);
    fail("");
    try {
      set(await call<Pair>(op, { name }));
      return true;
    } catch (e) {
      fail(String(e));
      return false;
    } finally {
      wait(false);
    }
  }
  useEffect(() => {
    if (!isTauri()) return;
    let live = true;
    void call<Pair>("pairStatus")
      .then((value) => {
        if (live) {
          set(value);
          if (quick && value.status !== "claimed") void start();
        }
      })
      .catch((e) => {
        if (live) fail(String(e));
      });
    return () => {
      live = false;
    };
  }, [quick]);
  return (
    <section className="box registration">
      {!quick && (
        <h2 className="icon-heading">
          <Icon name="cloud" />
          {developer ? "Cloud environment" : "Pair robot"}
        </h2>
      )}
      {developer ? (
        <>
          <p>
            Used on the next workstation start. Each environment keeps separate
            credentials.
          </p>
          {["production", "staging"].map((name) => (
            <button
              key={name}
              disabled={busy || info?.environment === name}
              onClick={() => run("environment", name)}
            >
              {name}
              {name === info?.environment ? " ✓" : ""}
            </button>
          ))}
        </>
      ) : (
        <>
          {info?.status === "claimed" ? (
            <p>Paired with {info.portal}</p>
          ) : (
            !quick &&
            !attempt && <p>Show a code to connect this robot to Vulcan.</p>
          )}
          {attempt ? (
            <RobotCode
              attempt={attempt}
              cancel={() => show(undefined)}
              finish={(status) => {
                set(status);
                show(undefined);
              }}
            />
          ) : (
            <>
              <button
                className="primary"
                disabled={busy || !info}
                onClick={start}
              >
                {busy
                  ? "Please wait…"
                  : info?.status === "claimed"
                    ? "Show new code"
                    : "Show pairing code"}
              </button>
              {info?.status === "claimed" && (
                <p>
                  Entering a new code in Studio replaces the current
                  registration.
                </p>
              )}
              {info?.status === "claimed" && (
                <button disabled={busy} onClick={() => run("pair")}>
                  Check connection
                </button>
              )}
            </>
          )}
        </>
      )}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
