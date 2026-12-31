#!/usr/bin/env bash
# The cached Debian root has /etc and the merged-/usr symlinks. Keep it
# alive without touching the mounted tools until actions/cache finishes.
set -euo pipefail
root="$RUNNER_TEMP/bookworm"
case "$1" in
  start)
    mkdir -p "$root"/{usr,opt} "$RUNNER_TEMP/cargo"
    printf '%s\n' '#include <unistd.h>' 'int main(void) { sleep(1800); return 0; }' |
      cc -static -x c -o "$RUNNER_TEMP/hold" -
    docker import "$RUNNER_TEMP/seed/base.tar" kiosk-early:bookworm
    docker run -d --rm --name kiosk-build --user "$(id -u):$(id -g)" \
      -e HOME=/tmp -e CARGO_HOME=/cargo -e RELEASE_TAG -e RUSTUP_HOME=/opt/rustup \
      -e PATH=/opt/cargo/bin:/usr/local/bin:/usr/bin:/bin \
      -v "$RUNNER_TEMP/cargo:/cargo" -v "$GITHUB_WORKSPACE:/src" -w /src \
      -v "$root/usr:/usr:ro" -v "$root/opt:/opt:ro" \
      -v "$RUNNER_TEMP/hold:/hold:ro" kiosk-early:bookworm /hold
    ;;
  check)
    # If the large cache was evicted or replaced, use the normal path.
    cmp "$root/base.tar" "$RUNNER_TEMP/seed/base.tar"
    docker exec kiosk-build bash -c 'cargo --version && pkg-config --modversion gtk4'
    ;;
  *) exit 2 ;;
esac
