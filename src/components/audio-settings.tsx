"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { call } from "./station";
import { Icon } from "./icon";
import type { AudioState } from "./audio-state";

export default function AudioSettings() {
  const [audio, setAudio] = useState<AudioState>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [volume, setVolume] = useState<number>();
  const [message, setMessage] = useState("");
  const [test, setTest] = useState<{ direction: string; message: string }>();
  const pending = useRef(false);
  const live = useRef(false);
  const reading = useRef(false);
  const revision = useRef(0);
  const refresh = useCallback(async () => {
    if (pending.current || reading.current) return;
    reading.current = true;
    const version = revision.current;
    try {
      const value = await call<AudioState>("audioStatus");
      if (live.current && version === revision.current) {
        setAudio(value);
        setError("");
      }
    } catch (e) {
      if (live.current && version === revision.current) {
        setAudio(undefined);
        setVolume(undefined);
        setError(String(e));
      }
    } finally {
      reading.current = false;
    }
  }, []);
  useEffect(() => {
    live.current = true;
    let timer: ReturnType<typeof setInterval> | undefined;
    function pause() {
      clearInterval(timer);
    }
    function resume() {
      pause();
      if (
        !live.current ||
        document.documentElement.dataset.screenIdle === "true"
      )
        return;
      void refresh();
      timer = setInterval(() => void refresh(), 1500);
    }
    queueMicrotask(resume);
    window.addEventListener("sourccey:screen-idle", pause);
    window.addEventListener("sourccey:screen-awake", resume);
    return () => {
      live.current = false;
      pause();
      window.removeEventListener("sourccey:screen-idle", pause);
      window.removeEventListener("sourccey:screen-awake", resume);
    };
  }, [refresh]);

  async function change(op: string, args: Record<string, unknown>) {
    if (!audio || pending.current) return;
    pending.current = true;
    revision.current += 1;
    setBusy(true);
    setError("");
    setMessage("");
    setTest(undefined);
    try {
      const value = await call<AudioState>(op, {
        session_id: audio.session_id,
        ...args,
      });
      if (live.current) {
        setAudio(value);
        setVolume(undefined);
        setMessage("Audio settings saved.");
      }
    } catch (e) {
      if (live.current) {
        setError(String(e));
        setAudio(undefined);
        setVolume(undefined);
      }
    } finally {
      pending.current = false;
      if (live.current) setBusy(false);
    }
  }
  async function testDevice(direction: string) {
    if (!audio || pending.current) return;
    const mic = direction === "microphone";
    pending.current = true;
    revision.current += 1;
    setBusy(true);
    setMessage("");
    setTest({
      direction,
      message: mic ? "Speak for 3 seconds, then listen…" : "Playing two notes…",
    });
    try {
      const result = await call<{ level?: number; played?: boolean }>(
        "audioTest",
        { session_id: audio.session_id, direction },
      );
      if (live.current)
        setTest({
          direction,
          message: mic
            ? typeof result.level === "number"
              ? (result.level > -48
                  ? "Sound detected and played back"
                  : "Very quiet · try speaking closer") +
                " (" +
                result.level +
                " dBFS)"
              : "No level returned"
            : result.played
              ? "Two notes played. Did you hear them?"
              : "Playback not confirmed.",
        });
    } catch (e) {
      if (live.current) setTest({ direction, message: String(e) });
    } finally {
      pending.current = false;
      if (live.current) {
        setBusy(false);
        void refresh();
      }
    }
  }
  const replayReady =
    audio?.speaker_connected &&
    audio.playback_enabled &&
    audio.playback_allowed &&
    audio.volume_percent !== 0;
  const supported = audio?.capabilities?.independent_switches === true;
  const healthy =
    !!audio && audio.executor_available && !audio.execution_fenced;
  return (
    <>
      <section className="box audio-intro">
        <span className="audio-hero-icon">
          <Icon name="speaker" />
        </span>
        <div>
          <h3>Sound, your way</h3>
          <p>Choose when Sourccey can listen and speak.</p>
        </div>
        <button
          className="icon-button"
          aria-label="Refresh audio status"
          disabled={busy}
          onClick={() => void refresh()}
        >
          <Icon name="refresh" />
        </button>
      </section>
      {error && (
        <p className="feedback" role="alert">
          {error}
        </p>
      )}
      {!audio && !error && <p role="status">Connecting to robot audio…</p>}
      {audio && !supported && (
        <p className="feedback" role="alert">
          Update the robot runtime to use independent audio controls.
        </p>
      )}
      {audio?.last_error && (
        <p className="feedback" role="alert">
          {audio.last_error}
        </p>
      )}
      {audio?.execution_fenced && (
        <p className="feedback" role="alert">
          Audio could not be stopped safely. Controls are unavailable; check the
          robot service.
        </p>
      )}
      <div className="audio-groups">
        {(
          [
            [
              "microphone",
              "Microphone",
              "microphone",
              audio?.microphone_connected,
              audio?.microphone_enabled,
              audio?.microphone_allowed,
              audio?.microphone_error,
            ],
            [
              "playback",
              "Speakers",
              "speaker",
              audio?.speaker_connected,
              audio?.playback_enabled,
              audio?.playback_allowed,
              audio?.speaker_error,
            ],
          ] as const
        ).map(
          ([
            direction,
            title,
            icon,
            connected,
            enabled,
            allowed,
            deviceError,
          ]) => (
            <section className="box audio-group" key={direction}>
              <div className="audio-setting-row">
                <span
                  className={`settings-category-icon category-${direction}`}
                >
                  <Icon name={icon} />
                </span>
                <div className="audio-setting-label">
                  <h3>{title}</h3>
                  <p>
                    {connected == null
                      ? "Connection not checked"
                      : connected
                        ? "Connected"
                        : "Unavailable"}
                    {audio ? ` · ${enabled ? "On" : "Off"}` : ""}
                  </p>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-label={`${title} enabled`}
                  aria-checked={enabled === true}
                  className="toggle"
                  disabled={
                    busy ||
                    !healthy ||
                    !supported ||
                    (enabled !== true && (!allowed || connected !== true))
                  }
                  onClick={() =>
                    void change("audioDirection", {
                      direction,
                      enabled: !enabled,
                    })
                  }
                >
                  <span />
                </button>
              </div>
              {deviceError && (
                <p className="hint" role="status">
                  {deviceError.includes("Select a stable ALSA")
                    ? direction === "playback"
                      ? "Multiple audio outputs detected. Select the USB speaker in the robot audio profile, then restart the host."
                      : "Multiple inputs detected. Select the microphone in the robot audio profile, then restart the host."
                    : deviceError}
                </p>
              )}
              {!deviceError && connected === false && (
                <p className="hint">
                  Check the USB connection and refresh. If the device is still
                  missing, check the robot audio profile.
                </p>
              )}
              {connected && allowed && !enabled && !deviceError && (
                <p className="hint">
                  {title} connected. Turn on the switch to allow{" "}
                  {direction === "playback" ? "playback" : "recording"}.
                </p>
              )}
              {audio && allowed === false && (
                <p className="hint">
                  Disabled by the trusted robot audio profile.
                </p>
              )}
              {direction === "microphone" ? (
                <>
                  <div className="audio-activity" role="status">
                    <span
                      className={`connection-dot${audio?.capturing ? " audio-live" : ""}`}
                    />
                    {!audio
                      ? "Status unavailable"
                      : typeof audio.capturing !== "boolean"
                        ? "Recording status unavailable"
                        : audio.capturing
                          ? "Listening / recording"
                          : "Not recording"}
                  </div>
                  <p className="hint">
                    Turning this on permits capture. Use Listen and Stop in
                    Inkling to record. Turning it off stops capture and audio
                    delivery.
                  </p>
                  {audio?.listening?.error && (
                    <p className="feedback" role="alert">
                      {audio.listening.error}
                    </p>
                  )}
                  {!!audio?.listening?.dropped_chunks && (
                    <p className="hint">
                      {audio.listening.dropped_chunks} audio chunks dropped.
                      Inkling must report these gaps.
                    </p>
                  )}
                </>
              ) : (
                <>
                  <div className="audio-volume-heading">
                    <label htmlFor="speaker-volume">Speaker volume</label>
                    <output htmlFor="speaker-volume">
                      {volume ?? audio?.volume_percent ?? "—"}
                      {(volume ?? audio?.volume_percent) != null ? "%" : ""}
                    </output>
                  </div>
                  <input
                    id="speaker-volume"
                    type="range"
                    min="0"
                    max="100"
                    step="1"
                    value={volume ?? audio?.volume_percent ?? 0}
                    disabled={
                      busy ||
                      !healthy ||
                      audio?.volume_supported !== true ||
                      audio?.volume_pending === true
                    }
                    onChange={(event) => setVolume(Number(event.target.value))}
                  />
                  <div className="audio-volume-footer">
                    <p className="hint">
                      {audio?.volume_supported
                        ? "Actual speaker output. Microphone gain stays separate."
                        : audio?.volume_error ||
                          "Speaker volume control unavailable."}
                    </p>
                    <button
                      disabled={
                        busy || volume == null || !audio?.volume_supported
                      }
                      onClick={() =>
                        void change("audioVolume", { volume_percent: volume })
                      }
                    >
                      Apply volume
                    </button>
                  </div>
                  <p className="hint" role="status">
                    {!audio || typeof audio.playing !== "boolean"
                      ? "Playback status unavailable"
                      : audio.playing
                        ? "Playing audio"
                        : "Not playing"}
                  </p>
                </>
              )}
              <div className="audio-test">
                <button
                  disabled={
                    busy ||
                    !healthy ||
                    !enabled ||
                    !allowed ||
                    connected !== true ||
                    audio?.playing ||
                    audio?.capturing ||
                    (direction === "microphone"
                      ? !replayReady
                      : audio?.volume_percent === 0)
                  }
                  onClick={() => void testDevice(direction)}
                >
                  <Icon
                    name={direction === "microphone" ? "microphone" : "play"}
                  />{" "}
                  Test {direction === "microphone" ? "microphone" : "speakers"}
                </button>
                <p className="hint" role="status">
                  {test?.direction === direction
                    ? test.message
                    : direction === "microphone"
                      ? replayReady
                        ? "Speak for 3 seconds. You’ll hear it once. No clip is saved."
                        : "Connect and enable speakers, then turn up the volume."
                      : audio?.volume_percent === 0
                        ? "Turn up the volume to test."
                        : "Listen for two notes."}
                </p>
              </div>
            </section>
          ),
        )}
      </div>
      {message && (
        <p role="status" className="hint">
          {message}
        </p>
      )}
      <p className="settings-footnote">
        Preferences are saved on the robot. A restart never resumes recording.
        Audio works with motor actions off.
      </p>
    </>
  );
}
