# Sourccey Kiosk

Dedicated Raspberry Pi 5 touchscreen app. Stack: Tauri 2, static Next.js App
Router export, React, Tailwind 4, TypeScript, Bun. This repository is separate
from the workstation desktop application.

- Use Bun and preserve the dependency lockfiles. Production serves `out/`
  directly through Tauri; do not add a Next.js/Node server to the boot path.
- Prefer build-time rendered components. Add client components only where
  interaction requires them; keep them small and avoid root providers.
- Keep startup local and independent of internet, authentication, updates,
  databases, models, and robot/camera initialization. Keep system fonts.
- Never display invented battery, network, motor, or camera status as live data.
- Hardware ownership belongs to `sourccey-host`, independently supervised by
  systemd. Do not open devices from the UI or start competing host processes.
- A UI restart or service reconnect must not implicitly resume robot movement.
- Run `bun run check` and relevant browser checks. For native changes, run
  `cargo fmt` and `cargo clippy --locked --manifest-path src-tauri/Cargo.toml
--all-targets -- -D warnings` too. Add tests for actual behavior or regressions,
  not copies of implementation details.
- GitHub browser/native tests are manual-only in
  `.github/workflows/manual-tests.yml`. Run them on demand when needed for ARM64
  validation. Do not add scheduled or push-triggered test runs.
- Preserve startup budgets in `scripts/check-performance.ts`. Distinguish
  desktop browser timings, native app timings, and physical Pi boot timings.
