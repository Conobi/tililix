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
ARG RUSTUP_SHA256=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:/opt/zig:$PATH
RUN curl -fsSL -o /tmp/rustup-init \
      "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/x86_64-unknown-linux-gnu/rustup-init" \
 && echo "${RUSTUP_SHA256}  /tmp/rustup-init" | sha256sum -c - \
 && chmod +x /tmp/rustup-init \
 && /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain "${RUST_VERSION}" \
 && rm /tmp/rustup-init
RUN cargo install --locked cargo-generate-rpm@0.21.1 && rm -rf /opt/cargo/registry

ARG ZIG_VERSION ZIG_SHA256 ZIG_URL ZIG_MIRROR_URL
COPY containers/install-zig.sh /usr/local/bin/install-zig.sh
RUN install-zig.sh /opt/zig
ENV ZIG_PATH=/opt/zig/zig
