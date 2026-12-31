# Sourccey Kiosk

The dedicated touchscreen interface for Sourccey robots on Raspberry Pi 5.
The installed UI uses **Tauri 2, Next.js, React, Tailwind CSS, and TypeScript**.
A second [GTK4 and Rust frontend](prototypes/gtk4/README.md) shares the
robot host and service adapters. It defaults to a read-only preview and
ships separately from the installed kiosk.

See [Pi memory sizing, power checks and benchmarks](docs/performance.md#memory-target-and-how-to-validate-it) for the 2 GB test plan.

This branch builds the Rust host with the touchscreen. Start with the
[observation-only Pi trial](robot/README.md) or use a separate development
image for [supervised calibration and QA](robot/README.md#full-branch-install-and-factory-qa).
For Studio connector v1, see [access and compatibility](docs/robot-runtime.md#studio-connector).

**Start with the [Pi installation and commissioning guide](docs/pi-install.md).**
For gauge checks and recovery, see [Battery diagnostics and recovery](docs/battery.md).
For the initial desktop replacement, follow the [first robot trial](docs/first-robot-trial.md).
This is a hardware trial build. Home, Robot and Settings run locally. The Pi
service provides local drive, workstation sessions, calibration, torque release,
telemetry and discovery. The kiosk includes pairing, network setup, a touch
keyboard, logs and signed software updates.

On a fresh Pi 5, run `sudo python3 setup/setup.py` from a trusted full checkout.
Setup downloads the signed package for the current tag or nearest first-parent
release tag. To test the native branch, use the development build below. The package
determines which touchscreen features are available. Use `--tag vX.Y.Z` to
select a published release, or `python3 setup/setup.py --build` as a regular
user on a development Pi to compile unreleased changes.
Setup starts LightDM when the display is free. Reboot if Pi boot settings changed,
then run `python3 deploy/doctor.py` as the kiosk account. Verify on real
hardware before rolling out to customers.

Tap **Device** in the top bar for live CPU, RAM, storage and thermals.
Agents can read the same values via [get_device_stats over MCP or one-shot JSON](docs/performance.md#device-stats-on-the-pi).

## Development

On a robot with a tagged kiosk installed, use the managed UI workflow:

```sh
bun run robot:dev:start
bun run robot:dev:status
bun run robot:dev:stop
```

It reuses the installed robot host and restores the tagged UI on exit/failure.
See [robot development](docs/robot-development.md) for prerequisites, SSH and
the single-host/single-UI guarantees. The commands below are for workstation
previews or an unprovisioned development image.

Use Node.js 24 LTS, Bun 1.4.5, a current stable Rust toolchain, and the native
[Tauri Linux prerequisites](https://v2.tauri.app/start/prerequisites/).
On Raspberry Pi, use **64-bit Raspberry Pi OS** and native ARM64 dependencies.

```sh
bun install --frozen-lockfile
bun run dev               # Frontend at http://127.0.0.1:1420
bun run tauri:dev         # Windowed native app
bun run tauri:dev:kiosk   # Fullscreen native app
```

The native commands require `cargo` on PATH. Hardware is not needed to build or
preview the interface. Dependency versions are pinned in `bun.lock` and
`src-tauri/Cargo.lock`.

For a browser preview through an HTTPS tunnel, set `SOURCCEY_DEV_TUNNEL_HOST`
to its generated hostname (without `https://`) before running `bun run dev`.
This allows that specific origin to connect to Next.js hot reload.

## Production

```sh
bun run check            # Lint, TypeScript, static build, startup asset budgets
bun run preview          # Inspect the production export at http://127.0.0.1:1420
bun run tauri:build:kiosk # Build the fullscreen Linux app and Debian package
```

Build on the target architecture or a configured matching build environment.
An x86-64 Debian package does not run on Raspberry Pi. Production embeds the
`out/` directory in the native app. Node.js, Bun, and a Next.js server are not
needed to launch the installed app. The preview server is a development tool.

The default native configuration is windowed for development; the kiosk overlay
enables fullscreen without decorations. Neither configuration starts robot
hardware or requests motion.

## Startup design

- Home renders the overview and hardware summary at build time. Hardware
  controls and pairing load when opened. With JavaScript disabled the hardware
  disclosure still lists the devices.
- Linux releases use a lean WebKitGTK profile. Set
  `SOURCCEY_WEBKIT_PROFILE=software` before launch to trade preview CPU time
  for lower renderer memory on Pi X11, or `stock` to restore WebKit defaults.
  See the [touchscreen measurements](docs/performance.md#touchscreen-profile-and-regression-checks).
- Fonts, styles, icons, and scripts are local. There are no font downloads,
  external image requests, analytics, database initialization or model imports
  on the UI boot path. Local status refreshes after rendering.
- A matching native/HTML background avoids a white flash. The native shell has
  no additional plugins. Allowlisted requests reach the local host, settings
  helper and fixed update jobs. A loaded-page marker supports rollback.
- Native release builds use optimization level 3, thin LTO, one codegen unit,
  stripped symbols, and abort-on-panic.
- Startup asset budgets fail the production build if the initial JS exceeds
  **200 KiB gzip**, CSS exceeds **12 KiB gzip**, or HTML exceeds **16 KiB raw**.
  Gzip is a comparison metric; Tauri's local asset delivery is not assumed to
  transfer gzip. Raw sizes are reported too.

The build currently uses Webpack because Turbopack's PostCSS worker cannot bind
its IPC port in the managed development environment. TypeScript checking stays
in-process for the same environment's child-output limitation. Both settings
affect build tooling, not the presence of a production server. TypeScript 6 is
pinned for compatibility with the current ESLint tooling.

See [performance measurement](docs/performance.md) for what is measured and how
to establish real Raspberry Pi power-on timings.

## Validation

```sh
bunx playwright install chromium webkit
bun run test:browser     # Build first; tests use a separate static server on 1421
bun run test:webkit      # Run after the Chromium suite on the same port
bun run tauri:check
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
```

Browser checks cover local-only startup, CSP errors, disabled robot controls,
1280×800 / 800×480 / 390×844 layouts, the JavaScript-disabled screen, and 404
responses. Set `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` to use an existing compatible
Chromium executable. GitHub Actions releases run only for version tags and keep
lint/type checks, updater/release tests, Rust formatting/Clippy and startup
budgets. Browser and native runtime tests run on demand through
**Actions → Manual kiosk tests → Run workflow**. There are no scheduled test runs.
Its optional `revision` field can select an exact release tag. Ordinary pushes
and pull requests trigger neither workflow. See the
[manual test guide](docs/releases-and-updates.md#manual-browser-and-native-tests).

## Releases and updates

See [the release and provisioning guide](docs/releases-and-updates.md) for signing
setup, tag releases, initial Pi installation, maintenance mode, and recovery.
The updater downloads prepared packages after startup; customer robots do not
build the application locally. A production signing key and Pi validation are
required before the first customer release.

## Runtime boundary

The [Rust robot service](robot/README.md) owns hardware, observations,
automatic calibration, torque release and factory QA. It starts with actions
disabled. The [bench guide](docs/first-robot-trial.md) covers the first trial.
System Python handles provisioning, updates, OS settings and diagnostics.
Enable workstation control explicitly before sending fresh actions. The UI communicates over a
private Unix socket. The workstation retains its own control and observation
channels. See [Pi installation](docs/pi-install.md) for operating assumptions,
migration details and hardware checks.

The setup entry point is `setup/setup.py`. Use `--tag vX.Y.Z` for a compiled
release, `--update --tag vX.Y.Z` for a UI update, and `--previous` for the saved
rollback build. Versioned HTTPS folders, including a DigitalOcean server, are
supported through `--release-base-url`. See the [Pi guide](docs/pi-install.md)
for retained builds, offline restores and release storage.

Production updates use the dedicated
[Spaces kiosk prefix](https://sourccey.nyc3.digitaloceanspaces.com/updater/sourccey-kiosk/layout.json).
The kiosk owns its `latest.json`, `latest.sig` and version folders there.
Desktop retains its existing updater manifest. Signed ARM64 release publication
requires the signing configuration and dedicated Spaces publishing secrets.
