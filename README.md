# Sourccey Kiosk

The dedicated touchscreen interface for Sourccey robots on Raspberry Pi 5.
Built with **Tauri 2, Next.js, React, Tailwind CSS, and TypeScript**.

This initial version is the application foundation: a responsive, pre-rendered
home screen and a minimal native shell. Robot controls, live telemetry, network
management, and runtime supervision are not implemented yet. Signed releases,
background update staging, maintenance-gated installation, and rollback are
implemented. Displayed hardware states
describe that lack of integration; they are not simulated hardware readings.

## Development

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
open this foundation. Dependency versions are pinned in `bun.lock` and
`src-tauri/Cargo.lock`.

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

- Home content is rendered at build time. The small software-update panel is
  interactive, but makes no calls until opened. The home screen and its native
  disclosures work with JavaScript disabled. Next.js ships its framework bootstrap.
- Fonts, styles, icons, and scripts are local. There are no font downloads,
  external image requests, analytics, route redirects, polling loops, database
  initialization, or model imports during UI startup.
- A matching native/HTML background avoids a white flash. The native shell has
  no additional plugins. Three narrowly scoped IPC commands read local update
  status or request fixed systemd jobs. A local loaded-page marker supports rollback.
- Native release builds use optimization level 3, thin LTO, one codegen unit,
  stripped symbols, and abort-on-panic.
- Startup asset budgets fail the production build if the initial JS exceeds
  **200 KiB gzip**, CSS exceeds **12 KiB gzip**, or HTML exceeds **32 KiB raw**.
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
bunx playwright install chromium
bun run test:browser     # Build first; tests use a separate static server on 1421
bun run tauri:check
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
```

Browser checks cover local-only startup, CSP errors, disabled robot controls,
1280×800 / 800×480 / 390×844 layouts, the JavaScript-disabled screen, and 404
responses. Set `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` to use an existing compatible
Chromium executable. GitHub Actions runs validation and ARM64 packaging only for
version tags, not ordinary pushes or pull requests.

## Releases and updates

See [the release and provisioning guide](docs/releases-and-updates.md) for signing
setup, tag releases, initial Pi installation, maintenance mode, and recovery.
The updater downloads prepared packages after startup; customer robots do not
build the application locally. A production signing key and Pi validation are
required before the first customer release.

## Runtime boundary

The planned runtime is the existing `sourccey-host` from
[`lerobot-robot-sourccey`](https://github.com/vulcan-forge/lerobot-robot-sourccey),
installed alongside a pinned
[`lerobot-vulcan`](https://github.com/vulcan-forge/lerobot-vulcan) revision and
supervised independently by systemd. The kiosk will connect to it. Runtime
installation and a systemd unit are intentionally left for that integration;
this starter does not install or start a second hardware owner.

The kiosk is separate from workstation recording, datasets, and training tools.
