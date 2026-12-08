# Releases and robot updates

The robot installs a prebuilt Linux ARM64 Debian package. It never compiles the
kiosk or refreshes LeRobot during an update. The UI, updater, and robot runtime
have independent lifecycles.

## Tag-only builds

Only pushes of `v*` tags run `.github/workflows/release.yml`. Branch pushes and
pull requests do not start Actions. Run `bun run check` locally. A tag must be a
valid `vMAJOR.MINOR.PATCH` version, optionally with a prerelease suffix, and must
match package.json, Tauri config, Cargo.toml, and the app entry in Cargo.lock.

The workflow validates signing configuration and versions, runs frontend,
browser and updater tests, and compiles on a native `ubuntu-24.04-arm` runner
inside `node:24-bookworm`. That gives us Debian 12's library baseline rather than
the newer Ubuntu host libraries. Rust 1.100.0 and dependency lockfiles are used;
compiler caches are retained. No ARM emulation is needed.

The package identity, architecture, version, size, and checksum are verified.
An Ed25519 signature authenticates the manifest. All assets are uploaded to a
draft GitHub Release before publication. Retrying can replace draft assets but
cannot overwrite an already published version. Never move/reuse published tags.

Stable tags become normal/latest releases. Prerelease tags, such as
`v0.1.1-rc.1`, never become the automatic update feed. Actual Raspberry Pi OS
Bookworm/Trixie hardware validation is required before customer rollout; an
x86-64 workstation build cannot establish ARM64 or Pi compatibility.

## One-time signing setup

On a trusted administrator computer with OpenSSL 3:

```sh
bun run release:keygen
```

The command creates a new keypair in ignored `.local/release-signing/` and
refuses to replace existing keys. Back up the private key securely; it must not
be committed or installed on robots.

In repository **Settings → Secrets and variables → Actions**, set:

| Type     | Name                       | Contents                         |
| -------- | -------------------------- | -------------------------------- |
| Secret   | `KIOSK_UPDATE_PRIVATE_KEY` | Entire `update-private.pem` file |
| Variable | `KIOSK_UPDATE_PUBLIC_KEY`  | Entire `update-public.pem` file  |

With an authenticated GitHub CLI, the equivalent is:

```sh
gh secret set KIOSK_UPDATE_PRIVATE_KEY --repo vulcan-forge/sourccey-kiosk < .local/release-signing/update-private.pem
gh variable set KIOSK_UPDATE_PUBLIC_KEY --repo vulcan-forge/sourccey-kiosk < .local/release-signing/update-public.pem
```

Missing signing configuration fails the workflow. Tests use temporary keys;
they do not configure production credentials. Provision robots with the public
key obtained independently from the release owner. A public key downloaded
alongside an update is never automatically trusted. Key rotation requires an
explicit trust migration.

## Make a release

Start with a prerelease for a test Pi:

```sh
bun run release:version 0.1.1-rc.1
bun run format
bun run check
git add .
git commit -m "Prepare kiosk 0.1.1-rc.1"
git tag v0.1.1-rc.1
git push origin main v0.1.1-rc.1
```

After testing, repeat with `0.1.1` and `v0.1.1`. The foundation is currently
0.1.0 and may alternatively be released as v0.1.0 once signing and Pi validation
are ready. Commits alone never distribute customer updates.

Each release contains `sourccey-kiosk_<version>_arm64.deb`, `update.json`,
`update.sig`, and `update-public.pem`. The public key is included for comparison
by administrators who already have a trusted copy.

## Provision a Pi once

Use an existing non-root kiosk account and 64-bit Pi OS. Stop the robot host.
Transfer `deploy/updater.py` and `deploy/provision.py` from the trusted checkout,
a signed release directory, and an independently trusted public key to the Pi.
Neither a compiler nor a source checkout is required there.

```sh
sudo python3 deploy/provision.py /path/to/release-directory \
  --public-key /path/to/trusted/update-public.pem \
  --kiosk-user sourccey
```

Provisioning verifies the release before installing it, installs display/runtime
libraries, sets up a dedicated LightDM/Openbox session, grants the kiosk account
permission to start only the two fixed updater jobs, and enables the timer.
It saves a verified copy of the installed release for rollback. It does not
install Python ML packages, touch calibration, start hardware, run a full OS
upgrade, or configure build swap. Reboot when ready to activate the new display
session and group membership; the command does not restart the current desktop.

The package includes the Python helper, system/user units, session launcher,
and narrow polkit rule. Installing the `.deb` alone does not select the kiosk
account, install a trust key, or activate a new graphical session.

## Update behavior

- The kiosk opens from bundled assets independently of the updater.
- Checks run 2–4 minutes after boot, then roughly 15–17 minutes after the last
  check finishes. Offline failures do not block the screen. A user can also
  request a check from **Software updates**.
- A check verifies a bounded signed manifest over HTTPS, rejects non-newer
  versions, downloads a bounded package, and verifies its hash and Debian
  metadata. A verified cached package is reused. Checking never installs.
- The UI reads local status only while its update panel is open. It performs
  no startup network requests or automatic update checks.
- Installation is explicit. There are no unattended installs or kiosk restarts.

Until the runtime supports a coordinated maintenance lease, an administrator
must stop `sourccey-host` and enable a root-owned, single-use five-minute permit:

```sh
sudo python3 /usr/lib/sourccey-kiosk/updater.py maintenance
```

Then select **Install and restart kiosk**, or run:

```sh
sudo python3 /usr/lib/sourccey-kiosk/updater.py apply
```

Keep the host stopped throughout maintenance. The helper checks for running host
processes again before installing; that check is not an exclusive runtime lease.
The robot integration must supply that contract before allowing an active host
to remain running during installation. Only the kiosk user service is restarted;
the updater never starts the robot or resumes movement.

## Rollback and recovery

Apply re-verifies the staged release and requires a signed backup matching the
currently installed version. `apt-get --no-download` avoids fetching dependencies
during activation. Releases requiring new system dependencies need administrator
provisioning. No build runs in the package's maintainer scripts.

The native app reports version, PID, and completed page load after restart. The
helper checks that report against the new user-service PID within 45 seconds.
This checks page loading, not every UI interaction or hardware capability.
Failed installation/page loading attempts to restore the prior verified package.

For explicit rollback, authorize maintenance and run:

```sh
sudo python3 /usr/lib/sourccey-kiosk/updater.py rollback
```

If installation and rollback cannot finish, the updater retains a durable
transaction journal and package copies, blocking further background updates.
After an administrator repairs any interrupted Debian package-manager state,
authorize maintenance and run:

```sh
sudo python3 /usr/lib/sourccey-kiosk/updater.py recover
```

Logs: `journalctl -u sourccey-kiosk-check.service -u sourccey-kiosk-apply.service`.
Public status: `/run/sourccey-kiosk-updater/status.json`. Private packages and
recovery files: `/var/lib/sourccey-kiosk-updater`. This recovers application
packages; it is not transactional OS-image updating.

## Test before customer rollout

Local tests use real OpenSSL signatures and inert Debian packages, with
privileged installation/session operations mocked. Browser tests exercise the
update panel against a mocked native bridge. No packages are installed on the
developer computer by these tests.

On a disposable Pi, test a prerelease for provisioning, offline boot, timer
checks, signature rejection, host-running rejection, successful update, page-load
rollback, and interrupted-install recovery. Validate the actual display session,
OS image, and storage before publishing the customer stable tag.

References: [GitHub ARM64 runners](https://docs.github.com/en/actions/how-tos/write-workflows/choose-where-workflows-run/choose-the-runner-for-a-job),
[Tauri Debian packaging](https://v2.tauri.app/distribute/debian/),
[OpenSSL signing](https://docs.openssl.org/3.0/man1/openssl-pkeyutl/).
