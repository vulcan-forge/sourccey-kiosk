# Install on a test Raspberry Pi 5

Use 64-bit Raspberry Pi OS Bookworm or Trixie. Run setup from a trusted
Sourccey Kiosk checkout as the normal robot login with sudo access. Use the
same account as the previous kiosk to retain its LeRobot calibration and
production/staging pairing files under `~/.cache/huggingface/lerobot`.
Keep the original SD card or an image for the first hardware trial. Stop the
old host, manual drive and desktop autostart before switching. Never run
two host implementations on the same robot.

## First test before a release exists

Install Node 24, Bun 1.4.5 and Rust/Cargo 1.100 with rustup on the **ARM64**
test Pi. Ensure they are on the login user's PATH. Then run

```sh
git clone https://github.com/vulcan-forge/sourccey-kiosk.git
cd sourccey-kiosk
uv run setup.py --build
sudo reboot
```

If the Pi has no uv yet, run `python3 setup.py --build` instead. Both entry
points use uv to create the Python 3.12 robot environment, install the pinned
CPU dependencies and check compatibility. Setup reuses an available uv
(0.8.4 or newer) or downloads a checksum-verified ARM64 executable for the
kiosk account. The service runs the prepared interpreter directly at boot.

This builds the fullscreen package with locked Bun and Rust dependencies,
retains caches and uses a local development signing key under
`.local/development`. Keep that checkout for subsequent builds. The release
timer is disabled on development installs. Use a fresh image for the production
signing key, or deliberately migrate trust after verifying the replacement key.
Setup refuses silent key replacement. Never copy the production private key to a Pi.

## Customer and factory installs

After the [first signed ARM64 release](releases-and-updates.md), provide an
independently trusted public PEM. From the checkout, choose **one** command.
Replace the example version with an actual published tag.

```sh
python3 setup.py --tag v0.1.0 --public-key ~/update-public.pem
python3 setup.py --latest-stable --public-key ~/update-public.pem
python3 setup.py --bundle ~/release --public-key ~/update-public.pem
```

With exactly one v-tag at HEAD, omitting the selector chooses that tag.
A missing or mismatched release fails without building. For a checkout-free
download install, copy trusted `setup.py`, `deploy/provision.py` and
`deploy/updater.py` with the same relative paths and specify the tag or latest.
The signed package supplies its matching runtime installer and revision pins.

Reboot when provisioning finishes. Full provisioning needs internet for OS and
Python dependencies, including CPU PyTorch. Some Python hardware dependencies
may compile. The release path avoids compiling Tauri and Next on the Pi.
Use `--ui-only` to skip runtime setup. On a prepared image with OS dependencies
already installed or cached, `--bundle DIR --offline` keeps the existing runtime.
For normal updates use **Software updates** and the maintenance procedure in
the release guide. A UI update does not change the active Python environment.
To upgrade that environment deliberately, rerun full setup for the desired
release with all sessions stopped, then reboot.

## What provisioning changes

- Installs the package and display dependencies, selects graphical boot and a
  dedicated LightDM/Openbox autologin session. Conflicting primary seat options
  are commented out with a backup at `/etc/lightdm/lightdm.conf.before-sourccey-kiosk`.
- Installs production USB port aliases, enables I²C/SPI when raspi-config is
  available, and adds the login to available robot device groups. Keep the
  production wiring layout. Resolve conflicting aliases before proceeding.
- Installs the pinned Vulcan LeRobot and Sourccey robot profile into a reusable
  per-user Python 3.12 environment. The signed package contains the source
  revisions and ARM64 CPU constraints. The installed supervisor lives in
  `/opt/sourccey-host`. Its systemd service runs as the kiosk account.
- Preserves NetworkManager profiles. Changing the account password requires
  the current password. A new kiosk may show a reminder even if the previous
  desktop changed it. Production is the default cloud environment. Select
  staging explicitly if needed. Local custom endpoints are not supported.
- Leaves calibration, battery configuration and flashing to commissioning.
  For factory battery work, stop the host service and use the installed robot
  package's documented gauge checks and explicit commissioning tools. Never
  flash as part of routine installation.

## Verify after reboot

```sh
cd ~/sourccey-kiosk
python3 deploy/doctor.py
systemctl status sourccey-host
systemctl --user status sourccey-kiosk
```

The doctor checks service status, network manager, device paths, battery and
the local protocol without requesting movement. Allow a few seconds for the
first battery sample. Check Settings → Service logs for errors. The runtime
log is also available at `/var/log/sourccey-host/runtime.log`.

1. Boot without internet. Check the touchscreen, Wi-Fi, Ethernet, hotspot,
   password keyboard, temperature and battery. Test registration separately.
2. Verify both arm calibrations and device assignments. Auto calibration
   applies packaged ranges. Full calibration physically moves the arms and lift.
   Support the arms before releasing torque.
3. In a controlled test area, verify local direction, release, loss of focus,
   UI termination, command timeout and stop. A new UI must explicitly restart
   a local session. Verify that a stopped session stays stopped after reboot.
4. Test LAN discovery, workstation control, all five cameras and required
   sensors. Workstation mode exposes the upstream network protocol on the LAN.
   Use a trusted isolated robot network. Test the actual workstation client's
   command cadence. A gap over the configured watchdog after commands begin
   ends the session and requires a fresh start. Test cloud relay separately.
5. Measure [physical boot and readiness](performance.md), then test a signed
   upgrade and rollback on a spare image before customer deployment.

The system service starts idle. It serializes hardware jobs and samples battery
while idle. The worker uses the pinned package's robot, protocol, telemetry and
relay classes with a kiosk-specific session loop. Local drive skips camera
initialization. Workstation mode still initializes cameras before readiness.
The touchscreen stop and software timeouts depend on responsive software and
hardware. Keep physical stop access during commissioning. UI rollback restores
only the kiosk package. Restore the saved image for a full migration rollback.

## Computer setup integration

Full setup now includes the Pi hardware prerequisites reviewed from
[computer-setup revision 28a1c1c](https://github.com/vulcan-forge/computer-setup/tree/28a1c1cf666aff672c7927a68b5ddc3897ba458a/2025/raspberry-pi).
They are shipped inside each signed kiosk package. One setup command handles
OS hardware preparation, runtime installation and kiosk installation.

- Enables I²C and SPI in a managed boot configuration block. A backup is saved
  beside config.txt before the first change. The block handles conditional
  config sections and repeated runs without duplicating settings.
- Uses the existing production USB power and Pi 5 fan profile. The robot power
  supply must support the attached USB load. This includes
  `usb_max_current_enable=1` and maximum fan PWM above 30°C, matching the source
  setup. See [Raspberry Pi power documentation](https://www.raspberrypi.com/documentation/computers/raspberry-pi.html).
- Installs GPIO/I²C and PortAudio libraries, ALSA capture/playback utilities,
  USB diagnostics and V4L2 diagnostics. Loads I²C, USB audio and USB camera
  kernel modules on reboot. USB microphones use the standard audio driver.
- Retains all five physical camera mappings and the front LiDAR mapping.
  Reloads and triggers device rules, then settles them. The doctor checks for
  five distinct camera targets and access permissions, and lists ALSA capture
  devices. Home hardware status distinguishes a microphone from audio output.

Reboot after full setup. Run `python3 deploy/doctor.py` as the kiosk account.
Microphone detection establishes capture-device presence. Test actual audio
capture through the robot audio runtime during commissioning. Full setup does
not record audio or guess a microphone when several capture devices exist.
A non-USB microphone may require a device-specific overlay. The audited
computer-setup repo does not specify one.

Local drive intentionally leaves cameras unopened. Start workstation mode to
verify frames from all five cameras and fresh LiDAR telemetry. The setup does
not run the old repo's development environment installers or recreate its
6 GB swap file. Use `--ui-only` for an ordinary kiosk reinstall that should
skip hardware preparation and runtime installation.
