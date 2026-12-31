# Native touchscreen

Use Rust 1.100.0 and GTK 4.8 or later. From the repository root on Linux,
with Xvfb and xauth installed, run the following checks.

```sh
cargo fmt --manifest-path kiosk/Cargo.toml --check
cargo clippy --locked --manifest-path kiosk/Cargo.toml --all-targets -- -D warnings
cargo build --locked --release --manifest-path kiosk/Cargo.toml
xvfb-run -a cargo test --locked --release --manifest-path kiosk/Cargo.toml -- --include-ignored --test-threads=1
xvfb-run -a python3 kiosk/screens.py kiosk/target/release/sourccey-gtk4
python3 -m unittest discover -s tests/updater
python3 -m unittest discover -s tests/release
```

The executable defaults to observation. Use `--offline` for local previews.
Only managed `--kiosk` sessions acquire the display lease and enable controls.
The installed launcher at `/usr/bin/sourccey-kiosk` passes maintenance flags
through to the same executable. The user service restores the display on exit.

## ARM64 package

On ARM64 Linux with Debian packaging tools, build the UI above, then run

```sh
cargo build --locked --release --manifest-path robot/Cargo.toml --features relay
robot/target/release/sourccey-host --self-test
python3 scripts/release/native_package.py
```

The unsigned archive under `dist/deb` is for inspection. Install through
[the signed workflow](../docs/releases-and-updates.md). Ensure GTK4 and
librsvg2-common are installed before an offline upgrade of a legacy device.
Use full provisioning to install missing system dependencies first.
