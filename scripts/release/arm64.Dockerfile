# Native tools only. No checkout, credentials or application files enter the image.
FROM debian:bookworm-slim
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential ca-certificates curl pkg-config python3 libgtk-4-dev \
      librsvg2-common libzmq5 xvfb xauth dbus-x11 openssl \
    && rm -rf /var/lib/apt/lists/*
RUN test "$(dpkg --print-architecture)" = arm64 \
    && curl --proto '=https' --tlsv1.2 -fsSL -o /tmp/rustup-init \
       https://static.rust-lang.org/rustup/dist/aarch64-unknown-linux-gnu/rustup-init \
    && chmod +x /tmp/rustup-init \
    && /tmp/rustup-init -y --no-modify-path --profile minimal \
       --default-toolchain 1.100.0 --component rustfmt,clippy \
    && rm /tmp/rustup-init && chmod -R a+rX /opt/rustup /opt/cargo \
    && rustc --version && cargo fmt --version && cargo clippy --version
