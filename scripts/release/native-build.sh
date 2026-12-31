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
echo "Checking $binary with the Bookworm toolchain"
cargo fmt --check
cargo clippy --release --locked --all-features --all-targets -- -D warnings
if [[ $1 == kiosk && $2 == test && -d target/release/deps ]]; then
    # A second target avoids Cargo's exclusive build lock. Keep the output
    # files independent because test and production profiles can differ.
    tests=$(mktemp -d target/test-build.XXXXXX)
    cp -a --reflink=auto target/release "$tests/"
    export GSK_RENDERER=cairo GTK_A11Y=none
    xvfb-run -n 102 cargo test --target-dir "$tests" --locked --release -- --include-ignored --test-threads=1 &
    suite=$!
fi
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
    flags=()
    if grep -q -- '--parallel' screens.py; then flags+=(--parallel); fi
    xvfb-run -n 101 python3 screens.py "$exe" "${flags[@]}" &
    screens=$!
    result=0
    if [[ -n ${suite:-} ]]; then
        wait "$suite" || result=1
    else
        xvfb-run -n 102 cargo test --locked --release -- --include-ignored --test-threads=1 || result=1
    fi
    wait "$screens" || result=1
    exit "$result"
  else
    cargo test --release --locked --all-features
    python3 -m unittest discover -s tests
  fi
fi
