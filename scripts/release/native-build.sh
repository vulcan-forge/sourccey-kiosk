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
if [[ $1 != robot || ${HOST_HIT:-} != true ]]; then
  cargo clean --release --locked -p "$binary"
fi
cargo fmt --check
cargo clippy --release --locked --all-features --all-targets -- -D warnings
cargo build --release --locked --all-features
exe="target/release/$binary"
if [[ $1 == robot ]]; then
  "$exe" --self-test
elif [[ -n ${RELEASE_TAG:-} ]]; then
  test "$("$exe" --version)" = "${RELEASE_TAG#v}"
fi

if [[ $2 == test ]]; then
  if [[ $1 == kiosk ]]; then
    export GSK_RENDERER=cairo GTK_A11Y=none
    # Separate displays let the screen inventory run during the test link.
    xvfb-run -n 101 python3 screens.py "$exe" &
    screens=$!
    result=0
    xvfb-run -n 102 cargo test --locked --release -- --include-ignored --test-threads=1 || result=1
    wait "$screens" || result=1
    exit "$result"
  else
    cargo test --release --locked --all-features
    python3 -m unittest discover -s tests
  fi
fi
