# Install on a test Raspberry Pi 5

Use 64-bit Raspberry Pi OS Bookworm or Trixie. Run setup from a trusted
Sourccey Kiosk checkout as the normal robot login with sudo access. Use the
same account as the previous kiosk to retain its LeRobot calibration and
production/staging pairing files under `~/.cache/huggingface/lerobot`.
Keep the original SD card or an image for the first hardware trial. Stop the
old host, manual drive and desktop autostart before switching. Run
`python3 setup/setup.py --preflight` before building or installing; it lists
competing processes without changing the system. Never run
two host implementations on the same robot.

## Fast setup on a fresh Pi

Use a full clone so Git can find the release tags. Connect the robot hardware
and keep power connected throughout [battery commissioning](battery.md).

```sh
git clone https://github.com/vulcan-forge/sourccey-kiosk.git
cd sourccey-kiosk
sudo python3 setup/setup.py
```

Setup uses the current release tag or the nearest tag along the first-parent
history, including release candidates. It verifies the signed package and
uses its compiled touchscreen app and pinned runtime. The checkout can apply
hardware fixes to older releases. New UI features need a package built with
those features. If the clone has no tags, use `--tag` with a published version.

Full setup attempts to enable I²C immediately, checks the Pi IMU drivers and
maps both audio directions when it detects one matching USB adapter. It enables
permitted audio preferences on first use and keeps existing choices. It only
programs a recognized factory gauge for the standard GoldenMate pack. Check the
final message for any unverified battery. If the I²C bus is still unavailable,
reboot, park the robot, stop `sourccey-host.service` and repeat full setup.
An existing learned gauge is preserved. Use `--skip-battery` for other packs.

## Development build on a test Pi

Install Node 24, Bun 1.4.5 and Rust/Cargo 1.100 with rustup on the **ARM64**
test Pi. Ensure they are on the login user's PATH. Then run

```sh
git clone https://github.com/vulcan-forge/sourccey-kiosk.git
cd sourccey-kiosk
uv run setup/setup.py --build
```

If the Pi has no uv yet, run `python3 setup/setup.py --build` instead. Both entry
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
python3 setup/setup.py --tag v0.1.0 --public-key ~/update-public.pem
python3 setup/setup.py --latest-stable --public-key ~/update-public.pem
python3 setup/setup.py --bundle ~/release --public-key ~/update-public.pem
```

A missing or mismatched release fails without building. For a checkout-free
download install, copy trusted `setup/setup.py`, `deploy/provision.py`,
`deploy/updater.py`, `deploy/progress.py`, `deploy/runtime_setup.py`, `deploy/hardware_setup.py` and `deploy/battery_setup.py` with the same relative paths and specify the tag or latest.
The signed package supplies its matching runtime installer and revision pins.

Setup starts the robot host with motor actions disabled on full installs.
It restarts LightDM automatically from a console or SSH when no desktop is in use.
If setup detects a desktop or cannot check sessions, save any open work and run
`sudo systemctl restart lightdm` over SSH. This closes graphical sessions.
Reboot before testing hardware if setup changed Pi boot settings. Existing SSH
sessions and systemd user managers may retain old groups until a full logout
and login or reboot.

Full provisioning needs internet for OS and
Python dependencies, including CPU PyTorch. Some Python hardware dependencies
may compile. The release path avoids compiling Tauri and Next on the Pi.
Use `--ui-only` to skip runtime setup. On a prepared image with OS dependencies
already installed or cached, `--bundle DIR --offline` keeps the existing runtime.
For a normal stable update, open **Software updates** and choose **Install and
restart kiosk**. Finish driving, QA or calibration first. The kiosk pauses
active observations, restores them with actions off and checks hardware.
An app update leaves the active Python environment unchanged.
To upgrade that environment deliberately, rerun full setup for the desired
release with all sessions stopped.

## What provisioning changes

- Installs the package and display dependencies, selects graphical boot and a
  dedicated LightDM/Openbox autologin session. Conflicting primary seat options
  are commented out with a backup at `/etc/lightdm/lightdm.conf.before-sourccey-kiosk`.
- Installs production USB port aliases, enables I²C/SPI in the Pi boot
  configuration, and adds the login to available robot device groups. Keep the
  production wiring layout. Resolve conflicting aliases before proceeding.
- Installs the pinned Vulcan LeRobot and Sourccey robot profile into a reusable
  per-user Python 3.12 environment. The signed package contains the source
  revisions and ARM64 CPU constraints. The installed supervisor lives in
  `/opt/sourccey-host`. Its systemd service runs as the kiosk account.
- Preserves NetworkManager profiles. Changing the account password requires
  the current password. A new kiosk may show a reminder even if the previous
  desktop changed it. Production is the default cloud environment. Select
  staging explicitly if needed. Local / Custom portal and API origins are available in Developer Settings.
  Use HTTPS for hosted servers; explicit local pairing also permits HTTP on a
  private numeric LAN address or loopback.
- Creates a trusted audio/event profile at `/etc/sourccey-kiosk/events.json`
  without replacing existing device choices. Speaker and microphone software
  switches default to on when the profile permits them. Pair with a code from the matching Vulcan app; see
  [connection and migration details](robot-runtime.md#vulcan-app-connection).
- Full setup commissions the standard GoldenMate 12.8 V 10 Ah 4S LiFePO4
  battery before starting the host. Use `--skip-battery` for a different pack.
  Keep power connected throughout setup. The installer only programs the
  BQ34Z100 (0x0100) running firmware 0x0201 with factory chemistry 0x0107
  and Update Status 0x00 or 0x04. It checks the data image checksum,
  runs a dry run, writes data flash only and verifies 0x4203 and 0x06.
  Learned and unfamiliar profiles are preserved. If I2C is unavailable,
  enable it and repeat full setup after reboot with the host stopped.
  UI updates, rollbacks and runtime repairs never commission the gauge.
  Verify pack voltage and current direction before relying on charge estimates.
  The kiosk marks the gauge red at 90% estimated error or higher, on invalid
  telemetry or when the battery reports a different chemistry.
- Full setup tests the Pi IMU driver imports in the host Python environment,
  including on previously installed releases. If the probe fails, setup installs
  the pinned gpiod dependency and retries. Runtime repair in this release
  includes the same test. Confirm actual sensor readings under Home > Hardware
  connections > IMU after the observation host starts.
- With one USB audio adapter matching 0c76:1203, setup maps capture, playback and the
  Speaker mixer to its ALSA card name. It preserves customized profiles.
  Setup preserves existing audio switch choices. Enabling a switch alone never
  starts playback or recording.

## Verify after activation

Use `robot-control status` to inspect the host. Explicitly enable waiting for
commands with `robot-control start`, then disable actions with
`robot-control stop`. Stopping actions preserves observations. Run these as
the kiosk login account or with sudo; see [terminal controls](robot-runtime.md#vulcan-app-connection).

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
   UI termination, command timeout and stop. A new UI must explicitly stop and
   start actions before touchscreen driving. Verify that a stopped session stays stopped after reboot.
4. Test LAN discovery, workstation control, all five cameras and required
   sensors. Workstation mode exposes the upstream network protocol on the LAN.
   Use a trusted isolated robot network. Test the actual workstation client's
   command cadence. A gap over the configured watchdog after commands begin
   ends the session and requires a fresh start. Test cloud relay separately with fresh command deadlines; see
   [the shared runtime and migration guide](robot-runtime.md).
5. Measure [physical boot and readiness](performance.md), then test a signed
   upgrade and rollback on a spare image before customer deployment.

The system service starts observations in the background after a short delay;
motor devices remain closed until control is explicitly enabled. Tap **Calibrate** once with the arms supported in the illustrated pose to start
standard calibration. Advanced calibration and QA still require explicit
confirmation before seeking mechanical limits and replacing saved ranges.
The supervisor checks that actions are off and no controller owns the robot.
It waits for the observation process to exit and for a fresh screen heartbeat
before starting the job.
The supervisor serializes hardware jobs and samples battery
while idle. Hardware sessions run the pinned package's shared `sourccey-host` entry point.
The kiosk contains no device/control loop or WebSocket implementation. Viewing
opens cameras without motor initialization. Enabling actions adds motor control
and touchscreen driving to that same observation host. Standalone local mode
remains available for diagnostics without cameras. Both paths disable the added
robot-side startup ramp. Touchscreen drive reuses the
desktop's keyboard mapper: it starts at the requested speed from rest and keeps
the existing forward/backward and strafe slew while moving. Direction changes
preserve both axes' smoothing state. Release and command expiry still stop the
hardware immediately; idle ticks let the mapper settle without sending motion.
Rotation retains the desktop mapping, which does not apply that translation slew.
This uses commanded output, not measured wheel speed.
The runtime revision supplies this behavior; rerun full setup to install it.
An ordinary UI update or rollback leaves the Python runtime unchanged.

Wheel behavior was compared with desktop revision `63f0648` (December 3, 2026),
whose LeRobot pin selected Sourccey `0.2.4.dev12`. The keyboard mapping, X/Y slew,
mecanum conversion and motor driver match that runtime baseline. Protocol,
session expiry and hardware ownership retain the current kiosk safeguards.
With the pinned robot packages installed in the active Python environment, run
`python -m unittest discover -s tests/runtime -v` to check rapid direction changes,
all three speed levels and immediate release through the real desktop mapper.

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
  kernel modules during setup and on reboot. USB microphones use the standard audio driver.
- Retains all five physical camera mappings and the front LiDAR mapping.
  Reloads and triggers device rules, then settles them. The doctor checks for
  five distinct camera targets and access permissions, and lists ALSA capture
  devices. Home hardware status distinguishes a microphone from audio output.

After applying any pending boot changes, run `python3 deploy/doctor.py` as the kiosk account.
Microphone detection establishes capture-device presence. Test actual audio
capture through the robot audio runtime during commissioning. Full setup does
not record audio or guess a microphone when several capture devices exist.
A non-USB microphone may require a device-specific overlay. The audited
computer-setup repo does not specify one.

The Robot page uses one green **Start Robot** / red **Stop Robot**
button with a Logs dropdown below, closed by default. Touchscreen arrows and lift controls in the separate
Controls section below the logs share the observation host with workstation
control. Stopping actions keeps observations running. Standalone local mode
leaves cameras unopened; use the supervised observation host to
verify frames from all five cameras and fresh LiDAR telemetry. The setup does
not run the old repo's development environment installers or recreate its
6 GB swap file. Use `--ui-only` for an ordinary kiosk reinstall that should
skip hardware preparation and runtime installation.

## Install, update and restore from one entry point

The entry point is `setup/setup.py`. Run it from the repository root or use its
absolute path from any directory. With no selector, a tagged checkout installs
that exact release. Between tags it selects the nearest first-parent release.
A missing explicit `--tag` fails without falling back to compilation.
Source builds check for Bun, Cargo/Rust and sudo before changing OS packages.

After the first install, stop the active robot session, then use these commands.
Update and restore operations retain the robot environment, calibration, boot
settings and networking. They restart only the kiosk application. The helper
obtains the maintenance permit and holds the hardware lock during installation.
Replace example tags with your published versions.

```sh
uv run setup/setup.py --update --tag v0.2.0
uv run setup/setup.py --update --latest-stable
uv run setup/setup.py --previous
uv run setup/setup.py --previous --tag v0.1.0
uv run setup/setup.py --previous --bundle /srv/releases/v0.1.0 --offline
```

`--previous` restores the previous verified build saved on the Pi without a
network request. `--previous --tag` selects an older release from storage.
`--bundle` accepts a version folder copied or mounted from the build server.
The current release is saved before changing versions, so it remains available
if you want to switch back. A failed loaded-page check automatically attempts
to restore the installed package. An interrupted double failure leaves recovery
material for the procedure in the release guide. Restoring the UI does not
restore older Python dependencies or firmware.

## DigitalOcean release folders

The same signed bundle can be served by GitHub Releases or an HTTPS directory
on your DigitalOcean server. Use a server with persistent storage and an HTTPS
web server configured to serve this layout.

```text
/srv/releases/updater/sourccey-kiosk/
  v0.1.0/  update.json, update.sig, sourccey-kiosk_0.1.0_arm64.deb
  v0.2.0/  update.json, update.sig, sourccey-kiosk_0.2.0_arm64.deb
  latest -> v0.2.0
  latest.json -> latest/update.json
  latest.sig -> latest/update.sig
```

To archive a freshly built signed bundle on that server, run the following
command from its kiosk checkout. It validates the signature and package, keeps
existing version folders and changes the latest symlink atomically. Existing
versions cannot be replaced with different content.

```sh
python3 scripts/release/archive.py --bundle dist/release \
  --folder /srv/releases/updater/sourccey-kiosk --public-key /secure/update-public.pem --latest
```

For production Spaces publishing, use the tag workflow described in the
[release guide](releases-and-updates.md#publication-architecture). It uploads
and verifies all five public assets, publishes the matching GitHub mirror, then
promotes stable discovery. Setup verifies discovery against the immutable
version signature, so an interrupted latest-pointer update can be retried.

For initial installation from the server, supply the HTTPS folder and trusted
public key. The folder address is saved for future background checks.

```sh
uv run setup/setup.py --tag v0.2.0 --public-key ~/update-public.pem \
  --release-base-url https://sourccey.nyc3.digitaloceanspaces.com/updater/sourccey-kiosk
```

You can override the folder for an individual update or restore with the same
`--release-base-url` parameter. Omit it to use the saved source or the kiosk
production Spaces prefix by default. Mirrors carry the
original signed manifests unchanged. They do not supply new trust keys.

A DigitalOcean build machine must produce an **ARM64** package against the
supported Debian library baseline, such as the Debian 12 environment in the
release workflow. An x86 server's native build will not run on the Pi. Building,
signing and archiving can happen on that machine. Configure the server URL,
HTTPS and release publishing before using this path. The existing `sourccey` NYC3 Space now has the kiosk prefix initialized.
Its `layout.json` is public. The latest manifest is created by publishing the
first signed ARM64 release.

## Product separation in Spaces

The production kiosk source is
`https://sourccey.nyc3.digitaloceanspaces.com/updater/sourccey-kiosk/`.
Desktop's existing `updater/latest.json` is independent. Kiosk checks read
`updater/sourccey-kiosk/latest.json` and its matching immutable version signature.
`latest.sig` is retained for compatibility. Version folders live
under `updater/sourccey-kiosk/vTAG/`. Publication never writes the desktop
manifest or its artifact directories.

To publish a signed bundle from a build machine, provide a bucket-scoped
Spaces credential through `SPACES_ACCESS_KEY_ID` and
`SPACES_SECRET_ACCESS_KEY`, then run the following command. Robot clients
need only the public HTTPS source and trusted signing public key.

```sh
uv run scripts/release/publish-spaces.py --bundle dist/release \
  --public-key /secure/update-public.pem --tag v0.0.1 --dry-run
```

This command verifies the bundle and prints its write plan without contacting
Spaces. The automated workflow stages immutable versioned files, verifies
readback and the GitHub mirror, then uses `--latest` only for stable tags.
It retains old versions and prevents older builds from regressing discovery.
Do not run a separate publisher concurrently with the Actions publisher.
The supplied DigitalOcean account token was used only for account setup, and
the temporary Spaces initialization key was revoked after use. It is not a CI
publishing credential. Configure dedicated publishing secrets before tagging.

For a fresh installation from a trusted checkout, setup now uses
`deploy/update-public-key.txt` automatically. An existing Pi always prefers
its installed trust key. You can override the source explicitly with
`--public-key`. The repository contains only the signing public key. The
private key is backed up locally under the ignored `.local/release-signing`.

The first production version is prepared as `v0.0.1`. If a test Pi already has
the earlier development package `0.1.0`, `0.0.1` is numerically older. Use
`--previous --tag v0.0.1` for that deliberate transition, or provision a fresh
image. Ordinary update checks continue to prevent implicit downgrades.

The [UI parity guide](ui-parity.md) maps the original kiosk screens to this app, including separate observation/action controls and maintenance-gated app/runtime repair.

## Idle display power

Choose **Settings → General → Touch to wake** to set the idle delay. The kiosk
remembers 1, 3 (default), 5, 10, 15 or 30 minutes, 1, 2 or 4 hours, or Never.
Longer delays and Never retain the three-minute inactivity cutoff for latched
touchscreen driving. At the selected delay the kiosk dims supported Linux
backlights to approximately 3% and shows **Touch to wake** with the latest
battery level in the upper right. Wake restores the brightness from before
dimming; the first touch/key only wakes the display. A latched touchscreen
movement is released on idle, while physically held controls count as active use.
Workstation actions, observations and robot services remain independent of this
display feature.

The package installs `/usr/lib/udev/rules.d/90-sourccey-backlight.rules` to grant
the `video` group write access to backlight brightness attributes only. Full
setup adds the kiosk login to that group. A fresh login applies membership. The normal
update path reloads the user unit and backlight udev rules. Native state is saved
privately under `$XDG_RUNTIME_DIR/sourccey-kiosk/backlight.json`; a fixed
`--restore-screen` helper runs after service exit/crash without starting a WebView
or robot host. A failed restore retains its backup for retry.

Verify original/dim/restored values in `/sys/class/backlight` on the actual Pi,
including a UI restart while dim and a wake touch over a drive button. HDMI/USB
displays may not expose hardware brightness control. The MPI7002 HDMI panel has a physical backlight switch. Where hardware control is unavailable, the kiosk shows the same low-luminance prompt and battery indicator on black.
A dark overlay alone does not establish power savings. Screen brightness percentage is not total robot power savings.
See the [kernel backlight interface](https://docs.kernel.org/gpu/backlight.html)
and [Raspberry Pi Touch Display 2 brightness documentation](https://www.raspberrypi.com/documentation/accessories/touch-display-2.html#change-display-brightness).

## Calibration and QA

Install the signed UI and matching robot runtime together for these controls.
A UI-only upgrade can require **Repair robot runtime** before a job can start.
Use **Robot → Calibrate** to see the pose. Tap **arm insert** for an overhead
view of the holder. Align each shoulder pan with its grommet strips, rest both
arms straight down. Turn each gripper so the line across its fingers follows the same 45° angle as the grommet strip on that side.
The illustrations use Sourccey v1.1 Fusion URDF meshes and are visual guides only.
The amber indicator flags missing or incomplete calibration files, or an arm
that is unavailable during active control.

- **Calibrate** sets arm references from the pose and applies the packaged
  ranges while preserving lift limits. After completion, use **Calibrate** again
  to repeat or expand **Saved calibration values** to inspect the last saved arm files.
- **Advanced** physically seeks limits on the lift and both arms and overwrites
  stored ranges. After the lift, the left arm starts first and the right arm
  follows three seconds later. Reserve this procedure for trained operators.
- **Settings → QA** is a supervised bench test. Use a secure stand with all wheels
  clear, allow full travel, support the arms against drops, and keep everyone
  outside the motion area. Keep a physical power cutoff within reach.
  Review the [OSHA guidance on robot testing and safeguarding](https://www.osha.gov/otm/section-4-safety-hazards/chapter-4)
  when planning the test area.

QA checks the IMU before motion, runs standard calibration, then a full reset.
It compares both arms with the starting pose using raw encoder positions and
offsets. A discrepancy over 45 ticks stops QA. Otherwise standard calibration
runs again automatically, replacing the measured arm ranges with packaged
ranges. QA then tests all twelve joints, both lift directions, and the six
wheel commands W/S, A/D and Z/X at the lowest drive setting. Verify wheel
rotation visually because the base has no encoder feedback.

The screen shows a stage history, IMU readings, battery voltage, audio device
availability, a front LiDAR scan and live previews of all five cameras. Only
the active QA screen receives previews. The service does not store frames.
Use Settings → Audio for the optional microphone and speaker tests.

Stay on the screen and supervise motion. **Stop now** interrupts the job.
Losing the screen heartbeat also requests a stop. Software cancellation depends
on the driver responding. An interrupted job may leave partially written ranges.
Verify calibration before enabling motion. When the job releases the hardware,
the supervisor restores previously running observations with actions off.
A previously idle robot stays idle.
