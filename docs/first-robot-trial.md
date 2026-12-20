# First robot trial

Prepare a signed ARM64 prerelease before switching the robot from Sourccey
Desktop. The first candidate is `v0.0.1-rc.4`, containing the three-minute idle
screen and Sourccey runtime 0.2.16 (`024837be6780a8723e368f04b9afba2407dfd86d`).
The LeRobot Vulcan pin remains `56d1c5b1829bb3f06e719f1bd80441bb117de77d`.
The local amd64 Debian package is for workstation validation; do not install it
on the Pi.

## Inspect the current robot

Use the robot hostname/address from your private inventory; do not commit it
here. Confirm its login and authorized SSH key. Stream the standalone scout from this checkout; it does not install files
or modify the robot:

```sh
ssh -i PATH_TO_ROBOT_KEY ROBOT_LOGIN@ROBOT_HOST 'python3 -' < deploy/scout.py
```

The report contains OS/model/architecture, available RAM/storage, enabled and
active legacy service names, device aliases/access, backlight capabilities and
paths to preserve. It does not read pairing tokens or calibration contents,
open cameras/motors, record audio, stop services or install packages. Missing
service-manager access and unreadable readings are explicit. Assess the output;
a successful report alone is not an installation or movement clearance.

Confirm Raspberry Pi 5, ARM64 and supported Raspberry Pi OS. Check all five
camera aliases resolve to distinct devices, the arm/LiDAR aliases, I2C/SPI and
available disk space. Confirm whether the touchscreen exposes a writable Linux
backlight. Record the current desktop/host launchers and service states before
choosing which exact units to disable. The scout does not discover every custom
Python host; setup's competing-process preflight remains required.

## Build the candidate

The published trial candidate is `v0.0.1-rc.4`. For a subsequent candidate, use
a new tag from a trusted development checkout with GitHub CLI repository access:

```sh
bun run release:preflight
git tag v0.0.1-rc.5
git push origin v0.0.1-rc.5
```

These are instructions for a future candidate, not confirmation that a new tag was pushed.
The release workflow is tag-only. It validates, builds on native ARM64 using the
Debian 12 library baseline, checks Rust formatting/Clippy, signs and uploads to
its own version folder. The published candidate is in:

`updater/sourccey-kiosk/v0.0.1-rc.4/`

It also publishes the GitHub prerelease. A prerelease does not advance the
stable `latest.json` feed. Check the completed workflow, signature, manifest
version/architecture and package checksum before installation. Confirm the Debian
prerelease version sorts below `0.0.1` before planning stable promotion. Never reuse or
move a published tag; use a new version if the candidate needs a change.

Browser and native runtime tests run manually, independently of tag publication.
Before a Pi trial, run the [manual suite](releases-and-updates.md#manual-browser-and-native-tests)
against the exact candidate tag and inspect its result.

The existing trusted public key is `.local/release-signing/update-public.pem`.
Transfer that public key independently to the Pi and verify its fingerprint.
Keep the private signing key on the administrator computer. Do not regenerate
release credentials or silently replace an existing robot trust key.

## Preserve the desktop and install

Keep the original boot media or a complete, bootable SD/NVMe image. Also retain
private copies of the existing desktop checkout/revision, service/autostart
configuration, hardware udev rules, boot/display configuration,
`~/.cache/huggingface/lerobot`, and any existing `~/.local/share/sourccey` runtime.
Credential/calibration backups are private and must not be committed or uploaded
with the release. File backups and UI rollback do not replace a full migration
recovery image.

Once the scout and recovery image are reviewed, stop and disable the identified
legacy desktop/host/manual-drive autostart entries. Keep their source and saved
configuration. Use the same non-root robot login as the old installation. From
a trusted kiosk checkout on the Pi:

```sh
python3 setup/setup.py --preflight
python3 setup/setup.py --tag v0.0.1-rc.4 --public-key ~/sourccey-kiosk-update-public.pem
```

Use full setup for this migration. `--update` and `--ui-only` leave the Python
runtime unchanged and would not install the new control/encoding architecture.
The application is downloaded prebuilt; OS and pinned Python dependencies still
need installation and may require downloads or compilation. Do not start the old
host alongside the new host. Reboot when setup completes and commissioning can
begin.

## Commission and decide whether to keep it

Run `python3 deploy/doctor.py` after reboot. Verify the installed runtime revision,
startup with actions disabled, calibration, all five cameras, LiDAR, microphone,
networking, fan readings, device permissions and logs. Device presence does not
prove operation; verify actual observations and audio separately.

In a controlled area, test touchscreen direction/reversal, lift up/down, release,
input expiry, focus loss, UI restart, LAN/cloud ownership, remote deadlines and
reconnect without movement resuming. Test with all cameras streaming. Measure
cold boot and input-to-motor-write timing; the workstation test results do not
establish Pi timings.

With the default three-minute timeout, verify the top-right battery indicator, physical dimming on supported panels, original
brightness restoration, first-touch consumption and UI crash/restart recovery.
Verify that unattended latched touchscreen movement stops, while remote services
remain available.

If migration fails, stop the kiosk host before restoring the saved desktop
configuration/runtime or booting the original image. A kiosk UI rollback alone
cannot restore the old Python runtime or OS settings. Remove legacy source and
launchers only after the trial succeeds. Publish a stable `v0.0.1` and test signed
upgrade/rollback on a spare image before customer rollout.
