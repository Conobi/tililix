# Build image for the .deb and the binary tarball (glibc of Debian 13).
FROM docker.io/library/debian:13
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      appstream build-essential ca-certificates curl desktop-file-utils dpkg-dev \
      gettext git libadwaita-1-dev libcairo2-dev libfontconfig-dev libglib2.0-dev \
      libgraphene-1.0-dev libgtk-4-dev libharfbuzz-dev libpango1.0-dev \
      libwayland-dev ncurses-bin pkgconf python3 python3-polib tar xz-utils zstd \
    && rm -rf /var/lib/apt/lists/*

ARG RUST_VERSION=1.95.0
ARG RUSTUP_VERSION=1.29.3
ARG RUSTUP_SHA256=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:/opt/zig:$PATH
RUN curl -fsSL -o /tmp/rustup-init \
      "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/x86_64-unknown-linux-gnu/rustup-init" \
 && echo "${RUSTUP_SHA256}  /tmp/rustup-init" | sha256sum -c - \
 && chmod +x /tmp/rustup-init \
 && /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain "${RUST_VERSION}" \
 && rm /tmp/rustup-init
RUN cargo install --locked cargo-deb@3.8.0 && rm -rf /opt/cargo/registry

ARG ZIG_VERSION ZIG_SHA256 ZIG_URL ZIG_MIRROR_URL
COPY containers/install-zig.sh /usr/local/bin/install-zig.sh
RUN install-zig.sh /opt/zig
ENV ZIG_PATH=/opt/zig/zig
