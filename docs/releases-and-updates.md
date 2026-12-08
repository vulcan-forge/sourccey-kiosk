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

Follow the [Pi installation guide](pi-install.md) for the full robot install,
source builds, exact tags, offline bundles and migration. The low-level
`deploy/provision.py` command defaults to display and update setup only.
The `setup/setup.py` entry point also provisions the robot unless explicitly skipped.
Installing the Debian package alone does not select a login or configure trust.

## Update behavior

- The kiosk opens from bundled assets independently of the updater.
- Checks run 2–4 minutes after boot, then roughly 15–17 minutes after the last
  check finishes. Offline failures do not block the screen. A user can also
  request a check from **Software updates**.
- A check verifies a bounded signed manifest over HTTPS, rejects non-newer
  versions, downloads a bounded package, and verifies its hash and Debian
  metadata. A verified cached package is reused. Checking never installs.
- The UI reads local status only while its update panel is open. It performs
  no startup update requests. Pending registration may refresh after rendering.
- Installation is explicit. There are no unattended installs or kiosk restarts.

Stop the control or maintenance session on the Robot page. The managed
supervisor can stay idle. Stop any legacy host. An administrator grants a
single-use five-minute maintenance permit with the following command.

```sh
sudo python3 /usr/lib/sourccey-kiosk/updater.py maintenance
```

Then select **Install and restart kiosk**, or run:

```sh
sudo python3 /usr/lib/sourccey-kiosk/updater.py apply
```

The managed supervisor refuses new sessions while the permit is live.
The updater takes the same exclusive lock as hardware sessions throughout
installation and recovery. Legacy hosts do not participate in that lock and
must stay stopped. Only the kiosk user service restarts during an update.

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

## Versioned storage and selected restores

See [the setup entry point and DigitalOcean folder layout](pi-install.md#digitalocean-release-folders).
`setup/setup.py --previous` obtains maintenance authorization after the robot
session is stopped and restores the saved signed build. For any retained
release use `--previous --tag vX.Y.Z` or `--previous --bundle DIR`. Normal
background checks continue to select only newer stable releases. Checks may
stage the current latest again after a rollback, but installation is explicit.

## Production kiosk storage

Kiosk release discovery uses
`https://sourccey.nyc3.digitaloceanspaces.com/updater/sourccey-kiosk/latest.json`
and its `latest.sig`. These are separate from the desktop updater. The first
signed release creates them. Until then checks report no published release.

Configure GitHub secrets `SPACES_ACCESS_KEY_ID` and `SPACES_SECRET_ACCESS_KEY`
for a dedicated publishing key scoped to bucket `sourccey`. Keep the existing
signing secret and public-key variable. The tag workflow verifies that these
are configured, publishes the signed bundle under the kiosk prefix, then
publishes the GitHub mirror. No branch-push build is added. A Spaces upload
cannot create a release trusted by robots without the signing key.
