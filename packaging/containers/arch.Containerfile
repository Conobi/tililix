# Build image for the Arch packages: rolling `rust` on purpose, Zig is a
# pinned PKGBUILD source, so none is installed here. makepkg runs as `builder`.
FROM docker.io/library/archlinux:latest
RUN pacman -Syu --noconfirm --needed \
      appstream base-devel cairo desktop-file-utils fontconfig gettext git glib2 \
      graphene gtk4 harfbuzz libadwaita libepoxy libglvnd namcap ncurses pango \
      python python-polib rust wayland zstd \
 && pacman -Scc --noconfirm
RUN useradd --create-home --shell /bin/bash builder
