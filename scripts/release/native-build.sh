#!/bin/bash
# Executed inside the same Bookworm environment for checks and releases.
set -euo pipefail
case "$1" in
  kiosk) binary=sourccey-gtk4 ;;
  robot) binary=sourccey-host ;;
  *) exit 2 ;;
esac
cd "$1"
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
    xvfb-run -a cargo test --locked --release -- --include-ignored --test-threads=1
    xvfb-run -a python3 screens.py "$exe"
  else
    cargo test --release --locked --all-features
    python3 -m unittest discover -s tests
  fi
fi
