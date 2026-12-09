"use client";
import { useEffect, useState } from "react";
import { call } from "./station";
type Environment = {
  environment: string;
  api: string;
  portal: string;
  customApi: string;
  customPortal: string;
};
export default function DeveloperSettings() {
  const [info, set] = useState<Environment>(),
    [environment, choose] = useState(""),
    [api, apiURL] = useState(""),
    [portal, portalURL] = useState(""),
    [busy, wait] = useState(false),
    [message, say] = useState("");
  useEffect(() => {
    let live = true;
    void call<Environment>("environmentStatus")
      .then((value) => {
        if (live) {
          set(value);
          choose(value.environment);
          apiURL(value.customApi);
          portalURL(value.customPortal);
        }
      })
      .catch((e) => {
        if (live) say(String(e));
      });
    return () => {
      live = false;
    };
  }, []);
  async function save(selected = environment) {
    wait(true);
    say("");
    try {
      const value = await call<Environment>("environment", {
        name: selected,
        ...(selected === "local" ? { api, portal } : {}),
      });
      set(value);
      choose(value.environment);
      say(
        "Environment saved. Restart observations to use the new environment.",
      );
    } catch (e) {
      say(String(e));
    } finally {
      wait(false);
    }
  }
  return (
    <section className="box">
      <h2>Environment</h2>
      <p>
        The selected environment controls cloud registration, API calls and
        WebSocket connections.
      </p>
      <div className="environment-grid">
        {(
          [
            [
              "production",
              "Production",
              "Connect this kiosk to the live Vulcan environment.",
            ],
            ["staging", "Staging", "Use staging for pre-release validation."],
            [
              "local",
              "Local / Custom",
              "Use your own development or custom host.",
            ],
          ] as const
        ).map(([value, title, description]) => (
          <button
            type="button"
            key={value}
            aria-pressed={environment === value}
            disabled={!info || busy}
            onClick={() => {
              choose(value);
              if (value !== "local") void save(value);
            }}
          >
            <strong>{title}</strong>
            <small>{description}</small>
          </button>
        ))}
      </div>
      {environment === "local" && (
        <fieldset disabled={!info || busy}>
          <div className="form-grid">
            <label>
              Local Portal URL
              <input
                autoComplete="off"
                value={portal}
                onChange={(e) => portalURL(e.target.value)}
                placeholder="https://your-vulcan-host"
              />
            </label>
            <label>
              Local API URL
              <input
                autoComplete="off"
                value={api}
                onChange={(e) => apiURL(e.target.value)}
                placeholder="https://your-vulcan-host"
              />
            </label>
          </div>
          <p className="hint">
            Use HTTPS for hosted servers, or HTTP on a private LAN for local
            development. The API host must serve the matching actions,
            observations and events routes.
          </p>
          <button
            className="primary"
            disabled={!api || !portal}
            onClick={() => void save()}
          >
            Save environment
          </button>
        </fieldset>
      )}
      <dl className="form-grid">
        <div className="row">
          <dt>Portal URL</dt>
          <dd>{info?.portal || "Unavailable"}</dd>
        </div>
        <div className="row">
          <dt>API URL</dt>
          <dd>{info?.api || "Unavailable"}</dd>
        </div>
      </dl>
      {message && (
        <p className="feedback" role="status">
          {message}
        </p>
      )}
    </section>
  );
}
