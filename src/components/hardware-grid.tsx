import Link from "next/link";
import { useState } from "react";
import type { AudioState } from "./audio-state";
import { BatteryIcon, type batteryView } from "./battery";
import { Icon } from "./icon";
import { Modal } from "./modal";
import type { HardwareDevice } from "./station";

export default function HardwareGrid({
  devices,
  battery,
  audio,
  observationsOff,
  openBattery,
}: {
  devices: HardwareDevice[];
  battery: ReturnType<typeof batteryView>;
  audio?: AudioState;
  observationsOff: boolean;
  openBattery: () => void;
}) {
  const [selected, select] = useState<string>();
  const current = devices.find((device) => device.name === selected);
  return (
    <>
      <div className="hardware-grid" aria-label="Hardware connection status">
        {devices.map((device) => {
          const { name, connected, icon } = device;
          const isAudio = name === "Microphone" || name === "Speakers";
          const issue =
            name === "Speakers"
              ? audio?.speaker_error
              : name === "Microphone"
                ? audio?.microphone_error
                : undefined;
          const disabled =
            connected === true &&
            (name === "Microphone"
              ? audio?.microphone_enabled === false
              : icon === "camera"
                ? device.off
                : name === "Speakers" && audio?.playback_enabled === false);
          const indicator = (
            <strong
              data-connected={
                connected === undefined ? "unknown" : String(connected)
              }
              data-disabled={disabled}
            >
              <span className="connection-dot" aria-hidden="true" />
              <span className="connection-status-text">
                {name === "Battery" && battery.uncertain
                  ? "Check gauge"
                  : issue
                    ? "Check setup"
                    : (name === "IMU" ||
                          (device.icon === "camera" && device.usb === true)) &&
                        connected === false
                      ? "No data"
                      : connected === undefined
                        ? "Not checked"
                        : connected
                          ? disabled
                            ? "Off"
                            : "Connected"
                          : "Not connected"}
              </span>
            </strong>
          );
          return (
            <button
              type="button"
              className="hardware-connection"
              aria-haspopup="dialog"
              data-audio={isAudio}
              key={name}
              data-connected={
                connected === undefined ? "unknown" : String(connected)
              }
              onClick={() =>
                icon === "battery" ? openBattery() : select(name)
              }
            >
              {icon === "battery" ? (
                <BatteryIcon className="hardware-device-icon" view={battery} />
              ) : (
                <Icon className="hardware-device-icon" name={icon} />
              )}
              <span className="hardware-device-name">{name}</span>
              {indicator}
            </button>
          );
        })}
      </div>
      <p className="hardware-note">
        Tap a device for details. Yellow means connected but off.
      </p>
      {current && (
        <HardwareInfo
          device={current}
          observationsOff={observationsOff}
          audio={audio}
          close={() => select(undefined)}
        />
      )}
    </>
  );
}

function HardwareInfo({
  device,
  audio,
  observationsOff,
  close,
}: {
  device: HardwareDevice;
  observationsOff: boolean;
  audio?: AudioState;
  close: () => void;
}) {
  const { name, connected, icon } = device;
  const mic = icon === "microphone";
  const sound = mic || icon === "speaker";
  const enabled = mic ? audio?.microphone_enabled : audio?.playback_enabled;
  const allowed = mic ? audio?.microphone_allowed : audio?.playback_allowed;
  const error = mic
    ? audio?.microphone_error || audio?.listening?.error
    : audio?.speaker_error;
  const active = mic ? audio?.capturing : audio?.playing;
  const status =
    device.icon === "camera" && device.off
      ? "Off"
      : connected === undefined
        ? "Not checked"
        : connected
          ? "Connected"
          : icon === "chip"
            ? "No sensor data"
            : "Unavailable";
  let explanation =
    connected === undefined
      ? "Waiting for a fresh reading from the robot host."
      : connected
        ? "The host is receiving fresh readings."
        : "Check the device connection and refresh the hardware list.";
  if (sound) {
    if (error) explanation = error;
    else if (!audio || !audio.executor_available || audio.execution_fenced)
      explanation =
        "The host audio service is unavailable. Check the host and refresh Audio settings.";
    else if (allowed === false)
      explanation = "The robot audio profile blocks this device.";
    else if (connected === false)
      explanation =
        "Check the USB connection and the device selected in the robot audio profile.";
    else if (connected && enabled === false)
      explanation = mic
        ? "Yellow means the microphone is connected but switched off. Turn it on in Audio settings to allow recording."
        : "Yellow means the speakers are connected but switched off. Turn them on in Audio settings to allow playback.";
    else if (connected && enabled)
      explanation = mic
        ? "The microphone is enabled. Recording starts separately."
        : "Playback is enabled. Check the volume if you cannot hear sound.";
  } else if (device.icon === "camera") {
    if (device.reporting === true)
      explanation = "The robot host is receiving frames from this camera.";
    else if (device.usb === false)
      explanation =
        "The Pi cannot detect this camera at its assigned USB port. Check the cable and port, then refresh Hardware connections.";
    else if (device.reporting === false)
      explanation =
        "The host is not receiving frames. Check the USB connection and make sure another app is not using the camera.";
    else if (observationsOff)
      explanation =
        "Observations are off. To check the camera, open Developer Settings → Robot maintenance and select “Start observations only”.";
    else
      explanation =
        "Waiting for the robot host to report this camera’s status.";
  } else if (
    observationsOff &&
    connected === undefined &&
    (icon === "chip" || icon === "robot")
  ) {
    explanation =
      "Observations are off. To check the IMU and arms, open Developer Settings → Robot maintenance and select “Start observations only”.";
  } else if (icon === "chip") {
    explanation =
      connected === true
        ? "The host is receiving motion and orientation sensor readings."
        : connected === false
          ? "The host has no healthy motion sensor reading. Check the Pi IMU drivers (gpiod and Blinka), then the I2C connection."
          : "Waiting for motion sensor readings from the observation host.";
  }
  return (
    <Modal title={name} close={close} className="system-modal">
      <p className="dialog-description">{explanation}</p>
      <dl className="system-readings">
        <div className="row">
          <dt>Connection</dt>
          <dd>{status}</dd>
        </div>
        {device.icon === "camera" && (
          <>
            <div className="row">
              <dt>USB device</dt>
              <dd>
                {device.usb === undefined
                  ? "Not checked"
                  : device.usb
                    ? "Detected"
                    : "Not detected"}
              </dd>
            </div>
            <div className="row">
              <dt>Camera feed</dt>
              <dd>
                {device.off
                  ? "Off"
                  : device.reporting === undefined
                    ? "Not checked"
                    : device.reporting
                      ? "Receiving frames"
                      : "No frames"}
              </dd>
            </div>
          </>
        )}
        {sound && (
          <>
            <div className="row">
              <dt>{mic ? "Microphone" : "Playback"} switch</dt>
              <dd>
                {enabled === undefined ? "Unknown" : enabled ? "On" : "Off"}
              </dd>
            </div>
            <div className="row">
              <dt>Activity</dt>
              <dd>
                {active === undefined
                  ? "Unknown"
                  : active
                    ? mic
                      ? "Recording"
                      : "Playing"
                    : "Idle"}
              </dd>
            </div>
            {!mic &&
              audio?.volume_supported &&
              audio.volume_percent != null && (
                <div className="row">
                  <dt>Volume</dt>
                  <dd>{audio.volume_percent}%</dd>
                </div>
              )}
          </>
        )}
      </dl>
      {sound && (
        <Link
          className="action primary hardware-settings-link"
          href="/settings/audio/"
          prefetch={false}
        >
          Open Audio settings <Icon name="arrow" />
        </Link>
      )}
    </Modal>
  );
}
