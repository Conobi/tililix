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
ARG RUSTUP_SHA256_X86_64=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
ARG RUSTUP_SHA256_AARCH64=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:/opt/zig:$PATH
COPY containers/install-rustup.sh /usr/local/bin/install-rustup.sh
RUN install-rustup.sh
RUN cargo install --locked cargo-deb@3.8.0 && rm -rf /opt/cargo/registry

ARG ZIG_VERSION ZIG_SHA256 ZIG_URL ZIG_MIRROR_URL
COPY containers/install-zig.sh /usr/local/bin/install-zig.sh
RUN install-zig.sh /opt/zig
ENV ZIG_PATH=/opt/zig/zig
