# Sourccey Kiosk

The Raspberry Pi touchscreen uses Rust and GTK4. The UI runs on Wayland
or X11, with local icons, images and CSS embedded in a single executable.
The supervised robot host owns hardware and starts with movement disabled.

## Development

On Linux install Rust 1.100.0, pkg-config, the GTK 4.8+ development headers,
librsvg2-common and the build tools. Run an offline preview from a checkout.

```sh
cargo run --locked --manifest-path kiosk/Cargo.toml -- --offline
```

For an installed robot follow [managed UI development](docs/robot-development.md).
For checks and offline renders see [the kiosk crate](kiosk/README.md).
The [performance guide](docs/performance.md) includes device statistics and MCP.

## Production

Use [Pi setup](docs/pi-install.md) for first installation. The service starts
the GTK4 app in kiosk mode. Updates and hardware discovery run separately.
[Tag builds](docs/releases-and-updates.md) compile the UI and host in parallel,
produce one signed ARM64 Debian package and publish the stable feed last.
Only a confirmed install can restart the running kiosk. The update system
keeps a signed rollback copy and monitors startup.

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
