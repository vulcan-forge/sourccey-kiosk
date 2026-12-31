# Sourccey Kiosk

Dedicated Raspberry Pi 5 touchscreen app. Rust, GTK4 and a separate supervised Rust host.

- Preserve both Cargo lockfiles. Maintain GTK 4.8 compatibility and embed local assets.
- Keep startup local and independent of internet, authentication, updates,
  databases, models, and robot/camera initialization. Keep system fonts.
- Never display invented battery, network, motor, or camera status as live data.
- Hardware ownership belongs to `sourccey-host`, independently supervised by
  systemd. Do not open devices from the UI or start competing host processes.
- A UI restart or service reconnect must not implicitly resume robot movement.
- Run the checks in kiosk/README.md for native, updater and packaging changes.
  Add tests for behavior and regressions.
- GitHub tests are manual-only in .github/workflows/manual-tests.yml.
  Release builds run on version tags. Keep hardware tests separate from CI.
- Measure startup, memory, CPU and readiness on the Pi. Separate physical
  cold boots from development builds and offline render timings.
