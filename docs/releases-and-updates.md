# Releases and robot updates

The Linux ARM64 Debian package includes the Rust robot service. A first
migration from the old host needs full provisioning with the previous host
stopped. Verify the new service and UI together before deploying a release.

## Tag-only builds

Only pushes of `v*` tags run `.github/workflows/release.yml`. Branch pushes and
pull requests do not start release builds. Tags must use
`vMAJOR.MINOR.PATCH` with an optional prerelease suffix. CI stamps
`kiosk/Cargo.toml` and its lockfile from that tag. Check the reviewed revision
with [the native suite](../kiosk/README.md) before release.

### Optional preparation on main

In Actions, run **Manual kiosk tests** on main with the planned tag in
`candidate` and leave `revision` empty. For example, use
`gh workflow run manual-tests.yml --ref main -f candidate=v0.0.2-rc.25`.
Wait for success and tag that exact commit. This prepares two unsigned
ARM64 binaries without creating a tag, signing anything or publishing.
The release accepts a complete pair from one successful attempt of that
workflow on main at the same SHA and version. Artifacts expire after seven
days. Missing, expired or mismatched pairs trigger a normal native build.
Measure preparation separately when comparing tag-to-publication times.

### Overlap an RC push with the manual checks

For a timed RC, put a Git trailer on the reviewed commit before pushing.
It must name the exact tag. In this example the commit message ends with
a blank line followed by `Kiosk-Candidate: v0.0.2-rc.27`. Use a new version
for each release. Run from a clean, up-to-date main branch with GitHub CLI
authenticated. The push creates both refs, then the explicit dispatch starts
the manual suite. Check the trailer before pushing.

```sh
tag=v0.0.2-rc.27
test "$(git show -s --format='%(trailers:key=Kiosk-Candidate,valueonly)' HEAD)" = "$tag" &&
  git tag -a "$tag" -m "Sourccey Kiosk $tag" HEAD &&
  git push --atomic origin HEAD:refs/heads/main "refs/tags/$tag" &&
  gh workflow run manual-tests.yml --ref main -f candidate="$tag"
```

The tag reserves a version immediately. The release runner waits for the
manual suite on that exact main SHA and tag. A failed or cancelled suite,
timeout or missing pair blocks signing. There is no fallback build for a
marked commit. Retry a transient dispatch failure on the same SHA, or
choose a new tag for changed source. Never move a tag. Without a matching
trailer, the usual prepared-pair or source-build behavior still applies.

### Prewarm for the next RC

For UI changes, dispatch the manual suite on the current remote main
**before** pushing the next commit. Two temporary hosted ARM64 runners
and a test runner load the environment and wait up to 180 polls. No
candidate compilation or tests start until the exact SHA lands on main.
Waiting consumes runner time.

Make one commit with the matching `Kiosk-Candidate` trailer above. It
must have the current remote main as its only parent. If you change any
of the build inputs listed in the diff below, use the after-push dispatch
instead.

```sh
tag=v0.0.2-rc.28  # choose an unused version
sha=$(git rev-parse HEAD)
git fetch origin main &&
  test "$(git show -s --format=%P HEAD)" = "$(git rev-parse origin/main)" &&
  test "$(git show -s --format='%(trailers:key=Kiosk-Candidate,valueonly)' HEAD)" = "$tag" &&
  git diff --quiet origin/main HEAD -- .github .cargo scripts/release robot kiosk/Cargo.lock kiosk/Cargo.toml &&
  git tag -a "$tag" -m "Sourccey Kiosk $tag" "$sha" &&
  gh workflow run manual-tests.yml --ref main -f candidate="$tag" -f next_sha="$sha"
```

As soon as the manual run appears on the expected parent with the
correct target SHA, push the commit and tag together. The test runner
can get to work while the ARM64 runners restore their caches. No fixed
sleep or container readiness check is needed. Do not dispatch again
while the first run is active.

```sh
parent=$(git rev-parse "$sha^")
title="Prewarmed $tag $sha"
gh run list --workflow manual-tests.yml --branch main --commit "$parent" \
  --event workflow_dispatch --json displayTitle,status \
  --jq '.[] | select(.status != "completed") | .displayTitle' |
  grep -Fxq "$title" &&
  git push --atomic origin "$sha:refs/heads/main" "refs/tags/$tag"
```

If the run is still being queued and the title is absent, repeat only
this last block. Start the timer before the dispatch request, and record
the push time separately.

GitHub records the dispatch on the parent. Every job fetches the new main
commit and checks its parent, inputs, trailer and clean checkout before
testing. The signer independently checks parent compatibility and requires
both binaries from one successful run and attempt, with the exact tag and
target SHA in their names. If prewarming fails, dispatch the ordinary
candidate on the pushed main SHA without `next_sha` and rerun the failed
release if needed. Keep the original tag.

Report elapsed time from prewarm dispatch and from push separately, ending
both measurements at the same kiosk readiness event.

### Build caches

The manual suite warms a Docker image built from
`scripts/release/arm64.Dockerfile` and separate Cargo caches. Run it on main
with both inputs blank to warm just the environment. Image keys follow the
Dockerfile. Update the recipe to refresh the base OS or compiler. A cold
runner builds the same image locally. Warm runners mount its unpacked
/usr and /opt trees read-only to avoid reimporting the large compiler
layers. The robot job keeps the build directory and its source timestamps
together under a key covering the robot tree, compiler and build scripts.
It compares the restored tree with the checkout before running Cargo. A
miss rebuilds the host with cached dependencies. Formatting, Clippy,
native probes, test binaries and screen checks still run for each candidate.

The versioned GTK executable passes its compiled package version to the
UI library at startup. A new RC always rebuilds the launcher and probes
its version. Cargo can reuse the library and its test binaries only for
an exact tree match covering the kiosk, Cargo configuration, runtime pins
and the shared device telemetry module. On a dependency-only cache hit,
the native build cleans the UI package first. All tests run again. The
22 render checks exercise the newly linked executable on a separate display.

On a warm GTK runner, a second small cache holds the base archive
without the compiler or libraries. Docker starts from this archive
before restoring the large tool and Cargo caches. Its initial process
only sleeps. Before running build commands, the action compares the two
base archives and probes Cargo and GTK inside the container. A missing
or incompatible base uses normal Docker startup.
After the last build or test command exits, the hosted runner stops the
disposable container in the background so cleanup can overlap artifact upload.
The test results still gate the upload and candidate selection.

The signing and publishing runners start together. For prepared candidates,
the runner validating the tag also downloads the pair, packages and signs it.
For tags without a matching candidate trailer, a missing pair triggers clean
ARM64 builds of both binaries and a separate signing job. Application code
never executes on the signer.

For a marked RC on its first attempt, the publisher checks the successful
candidate independently before preparing a private GitHub draft while the
isolated signer packages the binaries. A failure may leave an empty draft.
A retry reuses it. No assets are attached until the signed bundle passes
verification. For a new empty RC draft the publisher checks the release ID,
tag and draft status, uploads the five assets concurrently, reads back each
file by asset ID and compares its bytes with the signed bundle. It checks
the complete name and ID set again before opening the draft by ID. Retries
use the normal draft repair and published-release verification path.

Spaces checks all existing immutable files before writing
anything. Package, signature, key and checksum uploads and readbacks can
run in parallel. The manifest is written and checked last.

The publisher waits for this workflow run's signed artifact, verifies its
signature, source commit, runtime and assets, then stages the GitHub draft
and immutable Spaces folder concurrently. It opens the draft only after both
readbacks pass. A failed stage can leave a private draft to reuse on retry.
Stable discovery still advances last. Publisher jobs share one storage queue.

### Steering check after an update

On Robot, check the host's startup status before testing steering. An
observation-only installation or a failed arm check shows Steering locked
and keeps the pad inactive. The local status field
`sample.control.start_blocker` gives the reason. Joint travel warnings come
from `sample.motors`. Recheck live readings separately from startup checks.

On an authorized motion-enabled test station, Start steering requests a new
session. The pad requires host confirmation and a separate direction input.
Studio access is optional and collapsed by default. Closing it clears pending
selections. Never use a release smoke test to enable motors on a deployed robot.

### Packaging and release

The workflow validates signing configuration and versions. Separate native
ARM64 jobs compile the host and GTK4 UI in parallel on Debian 12 with Rust
1.100.0. Both use locked dependencies, Rust caches, formatting and Clippy.
The runner probes the host and checks the UI version without opening hardware.
A separate packaging job downloads both outputs, sets executable modes and
runs `scripts/release/native_package.py`. It creates a zstd-compressed Debian
archive directly with the target version. The signer checks file contents,
permissions and ownership against `deploy/package-files.json`.

The native package requires GTK 4.8 or newer and librsvg2-common. Provision
these dependencies before attempting an offline upgrade from a legacy image.
The first native-only upgrade retains the previous signed archive for rollback.

The package identity, architecture, version, size, and checksum are verified.
App versions retain SemVer; Debian prerelease metadata uses `~`, for example
`0.0.1~rc.4`, so the stable package sorts after its release candidates.
An Ed25519 signature authenticates the manifest. All assets are uploaded to a
draft GitHub Release before publication. Retrying can replace draft assets but
cannot overwrite an already published version. Never move/reuse published tags.

Stable tags become normal releases; the newest stable version becomes latest.
Prerelease tags, such as
`v0.1.1-rc.1`, never become the automatic update feed. Actual Raspberry Pi OS
Bookworm/Trixie hardware validation is required before customer rollout; an
x86-64 workstation build cannot establish ARM64 or Pi compatibility.

## One-time signing setup

On a trusted administrator computer with OpenSSL 3:

```sh
python3 scripts/release/release.py keygen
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

After reviewing and pushing `main`, run `python3 scripts/release/configure.py` with GitHub
CLI repository access. Do not regenerate complete existing credentials. Tag the
reviewed commit and push the tag; CI stamps the two application version files
from it. No local version bump or local application build is required.

Start the first Pi trial with an explicit prerelease:

```sh
git tag v0.0.1-rc.4
git push origin v0.0.1-rc.4
```

After Pi validation, a new stable tag advances the stable feed automatically:

```sh
git tag v0.0.1
git push origin v0.0.1
```

These examples are instructions, not confirmation that either tag has been
created. Tags must select a commit already on `main`. Branch pushes do not run
this workflow. Never move or reuse a published tag; fix a failed candidate with
a new version when its published bytes would change.

## Publication architecture

```mermaid
flowchart LR
  Tag[Push v* tag] --> Validate[Validate source and tag]
  Validate --> UI[Compile ARM64 UI]
  Validate --> Host[Compile ARM64 host]
  UI --> ARM[Package both executables]
  Host --> ARM
  ARM --> Sign[Sign manifest and seal five public assets]
  Sign --> Stage[Upload immutable DigitalOcean tag folder; verify readback]
  Stage --> Mirror[Publish or verify identical GitHub release]
  Mirror --> Stable{Stable tag?}
  Stable -->|yes| Latest[Verify again; promote latest.json last]
  Stable -->|no| Keep[Keep stable feed unchanged]
  Latest --> Label[Align GitHub latest label]
```

Private signing material exists only in temporary files during signing and is
removed afterward.

The signed `update.json` records the version, platform, package SHA-256/size,
source commit, native host version and protocol. The publisher verifies those
against the tag checkout and the independently configured public-key variable.
Every version folder and GitHub mirror contains exactly five public files:

- `sourccey-kiosk_<version>_arm64.deb`
- `update.json`
- `update.sig`
- `update-public.pem`
- `SHA256SUMS`

The checksum list is a manual verification aid; the signed manifest and an
independently trusted public key remain the installation authority. Extra files,
including accidental private keys, stop publication. The uploaded public key is
for comparison, not automatic trust bootstrap.

All DigitalOcean writes are restricted to the kiosk prefix:

```text
sourccey/
└── updater/sourccey-kiosk/
    ├── layout.json
    ├── latest.json
    ├── latest.sig
    ├── v0.0.1/
    │   ├── sourccey-kiosk_0.0.1_arm64.deb
    │   ├── update.json
    │   ├── update.sig
    │   ├── update-public.pem
    │   └── SHA256SUMS
    └── v0.0.1-rc.4/
        └── same five version-specific files
```

Older versions are retained. The desktop updater and its own latest files remain
outside this prefix. `layout.json` is descriptive metadata, not a trusted update
manifest. It is refreshed automatically from `deploy/release-storage.json`.

## Manual tests

Dispatch `.github/workflows/manual-tests.yml` for the reviewed native revision.
The read-only workflow runs the updater and release tests, ARM64 host tests,
GTK4 tests and offline render checks. It has no signing or publishing step.

Runs launched on `main` also seed the ARM64 compiler cache there, including
optimized dependencies that future tags can restore. Tag-scoped caches cannot
be shared with sibling tags. Run this workflow on demand when dependencies
change and the main cache needs warming. Release optimization settings
remain the same.

A matching `Kiosk-Candidate` trailer requires a successful manual run on
the same main commit and version before signing. Without that trailer,
a tag can still build from source if the manual tests fail or never run.
See [the timed RC procedure](#overlap-an-rc-push-with-the-manual-checks)
to require those checks for a Pi trial.

During development, coding agents run the local checks below and use manual
ARM64 CI when needed. Commit and push the revision before dispatching it:

```sh
python3 -m unittest discover -s tests/updater
python3 -m unittest discover -s tests/release
gh workflow run manual-tests.yml --ref main --field revision="$(git rev-parse HEAD)" \
  --repo vulcan-forge/sourccey-kiosk
```

## Latest promotion, failures and retries

The publisher compares every existing version object by size/SHA-256 before any
upload, refuses conflicting bytes, uploads the version manifest last and reads
all objects back. It publishes/verifies the GitHub mirror before advancing stable
discovery. Published GitHub assets are downloaded and compared on retries; they
are never clobbered. Only draft assets may be replaced with the verified bundle.

One queued publisher runs at a time. `queue: max` prevents rapid tag pushes from
replacing a pending publisher. Builds can finish out of order, so stable promotion
also compares signed semantic versions. An older build cannot move DigitalOcean
or the GitHub latest label backward. Prereleases retain their tag folder and
GitHub prerelease without changing stable discovery.

Two independent object writes cannot switch `latest.sig` and `latest.json`
atomically. The publisher writes/verifies the compatibility signature first and
**commits discovery by writing `latest.json` last**. Setup and the updater read
its version solely to select the fixed immutable `v<version>/update.sig` URL,
then authenticate the entire manifest before using package metadata. They do
not depend on the mutable `latest.sig` being from the same generation. Cached
old discovery therefore selects its matching old signature; installed-version
checks still prevent automatic downgrades. Interrupted promotion can be retried
without trusting a mismatched mutable signature.

A newly created GitHub draft can take a moment to appear in the release listing.
The publisher retries that metadata read with up to 15 seconds of total backoff,
without creating another draft or relaxing asset verification. If it remains
invisible, retry only the failed publish job using the existing signed artifact.

A failed upload/readback or GitHub mirror leaves stable discovery unchanged.
Rerun failed jobs while the same signed artifact is retained (14 days). Matching
published bytes are reused; different bytes require a new tag. If the final
GitHub label update fails after a successful promotion, retry verifies both
stores and repairs the label. Never run independent manual publishers
concurrently: DigitalOcean documents partial S3 compatibility and does not list
conditional `PutObject` headers. Production serialization is enforced by this
workflow, not an assumed S3 conditional-write guarantee. See
[Spaces API support](https://docs.digitalocean.com/reference/api/spaces/) and
[GitHub concurrency queues](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/control-workflow-concurrency).

To inspect a downloaded signed ARM64 bundle without publishing or credentials:

```sh
python3 scripts/release/release.py verify --bundle dist/release \
  --public-key .local/release-signing/update-public.pem --tag v0.0.1
python3 scripts/release/publish-spaces.py --bundle dist/release \
  --public-key .local/release-signing/update-public.pem --tag v0.0.1 --latest --dry-run
```

The dry run verifies all files and prints the possible object writes. It neither
loads boto3 nor contacts GitHub/DigitalOcean. Actual tag/ARM64/Spaces publication
still needs its first end-to-end CI run; simulated storage tests and an amd64
workstation build cannot establish Pi compatibility.

## Provision a Pi once

Follow the [Pi installation guide](pi-install.md) for the full robot install,
source builds, exact tags, offline bundles and migration. The low-level
`deploy/provision.py` command defaults to display and update setup only.
The `setup/setup.py` entry point also provisions the robot unless explicitly skipped.
Installing the Debian package alone does not select a login or configure trust.

## Before the first stable release

Only the authenticated publisher sets `stable_initialized` in the kiosk
`layout.json`. A release candidate can mark an absent stable manifest as
uninitialized. The first stable promotion retires that signal before writing
discovery files. Later release candidates preserve the initialized state.

A 403 on the default stable manifest means “no stable release yet” only if the
matching public layout explicitly says initialization is pending. Missing or
malformed metadata, other servers, explicit tags, signatures and packages retain
access errors. An older layout without this field cannot establish absence.
The layout cannot select a version or authorize an install. After promotion,
verify public access to the stable manifest and immutable signature, then check
discovery on a test kiosk running an older version.

## Update behavior

- The kiosk opens from bundled assets independently of the updater.
- The timer schedules a check 15 seconds after boot and 60 seconds after
  each completed check, plus up to five seconds of jitter and one second
  of timer accuracy. Network and service startup add time. **Software updates**
  can request a check immediately. Offline failures leave the UI running.
- Unchanged stable feeds require a single HTTPS request. The updater verifies
  the fresh manifest against the pinned key using a cached signature when the
  manifest digest matches. Missing or corrupt cache entries trigger a fresh
  signature fetch. A successful download is renamed into place on the same
  filesystem. The updater checks the staged package again before installation.
- A check verifies a bounded signed manifest over HTTPS, rejects non-newer
  versions, downloads a bounded package, and verifies its hash and Debian
  metadata. A verified cached package is reused. Checking never installs.
- Home and the update panel read local status. The UI makes no update
  requests to the release server during startup.
- Installation is explicit. There are no unattended installs or kiosk restarts.

### Touchscreen installation

Finish driving, calibration or QA and switch off motor actions. Tap **Install
and restart kiosk** on the update page. A local, active kiosk user can start
the fixed systemd apply job for a newer signed stable package already staged
on the robot. This path accepts no user-supplied URL, package or version and
never creates a maintenance permit. The existing kiosk must already include
this updater. Older versions need their existing installation procedure once.

The updater authenticates both packages before pausing an active, unowned
observation session. It refuses stale control state and conflicting sessions.
It takes the exclusive hardware lock during installation and rollback. After
the kiosk reports ready or a rollback succeeds, it releases the lock and
requests observation mode only if it paused the same session. Intentionally
idle robots stay idle. An incomplete transaction requires recovery first.

The updater waits up to 45 seconds for the IMU, 12 arm motors and five cameras
to report with actions off. Missing readings appear under **Check hardware**
on Home and in Software updates. This warning records the post-update check.
It does not trigger rollback. The updater activates the packaged host on existing native installations.

### Administrator maintenance

Stop the observation host and any legacy controllers before runtime repair,
reinstallation or administrator operations. An administrator grants a
single-use five-minute permit for one such operation.

```sh
sudo python3 /usr/lib/sourccey-kiosk/updater.py maintenance
```

For a manually staged package, run the following command while the permit is valid.

```sh
sudo python3 /usr/lib/sourccey-kiosk/updater.py apply
```

The supervisor refuses new sessions while the permit is live. Legacy hosts
must stay stopped because they do not participate in the hardware lock.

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
privileged installation/session operations mocked. GTK4 tests cover the native update panel. No packages are installed on the
developer computer by these tests.

On a disposable Pi, test a prerelease for provisioning, offline boot, timer
checks, signature rejection, host-running rejection, successful update, page-load
rollback, and interrupted-install recovery. Validate the actual display session,
OS image, and storage before publishing the customer stable tag.

References: [GitHub ARM64 runners](https://docs.github.com/en/actions/how-tos/write-workflows/choose-where-workflows-run/choose-the-runner-for-a-job),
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
and the matching immutable version signature. `latest.sig` is retained for
compatibility. These are separate from the desktop updater. The first
signed release creates them. Until then checks report no published release.

Configure GitHub secrets `SPACES_ACCESS_KEY_ID` and `SPACES_SECRET_ACCESS_KEY`
for a dedicated publishing key scoped to bucket `sourccey`. Keep the existing
signing secret and public-key variable. The tag workflow verifies that these
are configured, publishes the signed bundle under the kiosk prefix, then
publishes the GitHub mirror. No branch-push build is added. A Spaces upload
cannot create a release trusted by robots without the signing key.

## One-time setup and routine tag releases

Run `python3 scripts/release/configure.py` after authenticating the GitHub CLI with
repository Actions Secrets and Variables permissions. With authorization to
create the publishing credentials, `python3 scripts/release/configure.py --configure` creates missing
signing and bucket-scoped Spaces credentials, stores private values as
encrypted repository secrets, and preserves existing complete configuration.
The signing keypair remains under ignored `.local/release-signing` for backup.
Spaces credentials are passed through memory and stdin, without printing them.

Once configured, commit and push the source you want to release, then push a
new tag. The application version is stamped from the tag automatically in CI.
For example, the first release can be requested with the following commands.

```sh
git tag v0.0.1
git push origin v0.0.1
```

The workflow validates the application, builds natively on the GitHub ARM64
runner using Debian 12 libraries and compiler caches, signs the release,
verifies the uploaded version folder in Spaces, publishes the GitHub Release
mirror, then advances the kiosk latest manifest for newer stable tags. Prereleases
retain their version folder without changing the stable latest manifest.
No local application build is necessary when pushing a tag.

`layout.json` only describes the storage layout. It contains no robot telemetry
and is not the version-discovery manifest. The updater trusts the separately
signed `latest.json`.

Fresh installs and existing installed kiosks use the same signed release
bundle. Initial provisioning installs the OS/hardware prerequisites and the
packaged Rust service. `--update` changes the kiosk package and retains
the previous version. Device-side checks and downloads are automatic.
Installation remains an explicit action while the robot session is stopped.
Physical Pi installation and power-on timing still require hardware validation.
