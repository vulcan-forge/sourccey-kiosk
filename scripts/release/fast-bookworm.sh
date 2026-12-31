#!/usr/bin/env bash
# Use the same cached Debian root as the Docker path, in a private namespace.
# Only GTK with locked dependencies restored can run without a network.
set -euo pipefail
image="$RUNNER_TEMP/bookworm"
root="$RUNNER_TEMP/gtk-root"
wrapper=/usr/bin/bwrap
if [[ $1 == probe ]]; then
    if [[ ! -x $wrapper && ! -x "$RUNNER_TEMP/gtk-tools/usr/bin/bwrap" ]]; then
        echo "Fetching the runner distribution bubblewrap package"
        # Read the distribution package from the runner's configured apt index.
        # No system installation or elevated permissions are needed.
        (
            cd "$RUNNER_TEMP"
            timeout 18 apt-get -o Acquire::Retries=0 download bubblewrap
            dpkg-deb -x bubblewrap_*_arm64.deb gtk-tools
        )
    fi
    echo "Checking offline Bookworm support"
    mkdir -p "$root"/{usr,opt,dev,proc,tmp,run,src,cargo} "$RUNNER_TEMP/cargo"
    tar --no-same-owner -xf "$image/base.tar" -C "$root"
fi
if [[ ! -x $wrapper ]]; then wrapper="$RUNNER_TEMP/gtk-tools/usr/bin/bwrap"; fi
exec "$wrapper" --unshare-all --die-with-parent --new-session --clearenv \
    --ro-bind "$root" / --ro-bind "$image/usr" /usr --ro-bind "$image/opt" /opt \
    --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run \
    --bind "$GITHUB_WORKSPACE" /src --bind "$RUNNER_TEMP/cargo" /cargo --chdir /src \
    --setenv HOME /tmp --setenv CARGO_HOME /cargo --setenv RUSTUP_HOME /opt/rustup \
    --setenv PATH /opt/cargo/bin:/usr/local/bin:/usr/bin:/bin \
    --setenv CARGO_NET_OFFLINE true --setenv RELEASE_TAG "${RELEASE_TAG:-}" \
    "${@:2}"
