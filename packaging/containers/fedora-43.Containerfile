# Build image for the .rpm (Fedora 43 library sonames).
FROM registry.fedoraproject.org/fedora:43
RUN dnf -y install --setopt=install_weak_deps=False \
      appstream cairo-devel cairo-gobject-devel ca-certificates curl desktop-file-utils \
      fontconfig-devel gcc gcc-c++ gettext git glib2-devel graphene-devel gtk4-devel \
      harfbuzz-devel libadwaita-devel libepoxy-devel mesa-libEGL ncurses pango-devel \
      pkgconf-pkg-config python3 python3-polib rpm-build tar wayland-devel xz zstd \
 && dnf clean all

ARG RUST_VERSION=1.95.0
ARG RUSTUP_VERSION=1.29.3
ARG RUSTUP_SHA256_X86_64=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
ARG RUSTUP_SHA256_AARCH64=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:/opt/zig:$PATH
COPY containers/install-rustup.sh /usr/local/bin/install-rustup.sh
RUN install-rustup.sh
RUN cargo install --locked cargo-generate-rpm@0.21.1 && rm -rf /opt/cargo/registry

ARG ZIG_VERSION ZIG_SHA256 ZIG_URL ZIG_MIRROR_URL
COPY containers/install-zig.sh /usr/local/bin/install-zig.sh
RUN install-zig.sh /opt/zig
ENV ZIG_PATH=/opt/zig/zig
