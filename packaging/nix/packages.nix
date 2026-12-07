# Tools and libraries shared by the dev shell and, later, the package build.
# `tools` run on the build machine; `libs` are what pkg-config must find.
# Not here on purpose: podman (a Nix-store podman lacks the setuid newuidmap that
# rootless mode needs off NixOS and would shadow the host's; the host provides it),
# lintian, rpmlint, namcap and cargo-generate-rpm (absent
# from nixpkgs; plans install them in the distro containers) and cargo-about /
# cargo-deny (nixpkgs is older than the pins in scripts/notices.py and deny.toml:
# `cargo install --locked`).
pkgs: {
  tools = with pkgs; [
    # Rust 1.95 from rust-toolchain.toml: nixpkgs-unstable only has 1.99.
    (rust-bin.fromRustupToolchainFile ../../rust-toolchain.toml)
    zig_0_17
    gcc
    pkg-config
    git
    cacert
    gettext
    # glib-compile-resources for tililix-gtk's build script.
    glib.dev
    uv
    zstd
    cargo-deb
    dpkg
    rpm
    appstream
    # Workflow and shell-script linters for .github/.
    actionlint
    shellcheck
    desktop-file-utils
  ];

  libs = with pkgs; [
    gtk4
    libadwaita
    pango
    cairo
    glib
    graphene
    gdk-pixbuf
    libepoxy
    wayland
    libx11
  ];
}
