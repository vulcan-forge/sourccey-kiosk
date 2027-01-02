#!/bin/bash
# Executed inside the same Bookworm environment for checks and releases.
set -euo pipefail
case "$1" in
  kiosk) binary=sourccey-gtk4 ;;
  robot) binary=sourccey-host ;;
  *) exit 2 ;;
esac
cd "$1"
# A dependency cache can outlive its original application sources.
echo "Starting native $1 checks"
if [[ $1 != robot || ${HOST_HIT:-} != true ]]; then
  cargo clean --release --locked -p "$binary"
fi
if [[ $1 == kiosk && -f ui/Cargo.toml && ${UI_HIT:-} != true ]]; then
  cargo clean --release --locked -p sourccey-ui
fi
echo "Checking $binary with the Bookworm toolchain"
cargo fmt --all --check
cargo clippy --release --locked --workspace --all-features --all-targets -- -D warnings
cargo build --release --locked --all-features
exe="target/release/$binary"
if [[ $1 == robot ]]; then
  "$exe" --self-test
elif [[ -n ${RELEASE_TAG:-} ]]; then
  test "$("$exe" --version)" = "${RELEASE_TAG#v}"
fi

if [[ $2 == test ]]; then
  if [[ $1 == kiosk ]]; then
    # Keep release and test fingerprints in one cache. Tests run every
    # time, on an independent display alongside the versioned executable.
    export GSK_RENDERER=cairo GTK_A11Y=none
    xvfb-run -n 102 cargo test --workspace --locked --release -- --include-ignored --test-threads=1 &
    suite=$!
    flags=()
    if grep -q -- '--parallel' screens.py; then flags+=(--parallel); fi
    xvfb-run -n 101 python3 screens.py "$exe" "${flags[@]}" &
    screens=$!
    result=0
    wait "$suite" || result=1
    wait "$screens" || result=1
    exit "$result"
  else
    cargo test --release --locked --all-features
    # Manual checks without a candidate tag also exercise the real delays
    # on simulated serial ports. Keep these out of timed release builds.
    if [[ -z ${RELEASE_TAG:-} ]]; then
      cargo test --release --locked --all-features --lib -- --ignored --test-threads=1 \
        timed_rc48_shoulder_climb_and_return rc52_timed_paired_sweeps
    fi
    python3 -m unittest discover -s tests
  fi
fi
