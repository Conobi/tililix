<p align="center">
  <img src="data/icons/hicolor/scalable/apps/bi.cono.tililix.Tililix.svg" width="128" alt="">
</p>

<h1 align="center">Tililix</h1>

<p align="center">
  <a href="https://github.com/Conobi/tililix/releases"><img alt="Latest release" src="https://img.shields.io/github/v/release/Conobi/tililix?style=flat-square"></a>
</p>

Tililix is yet another customizable terminal emulator, with a cool UX and a really simple UI (in native GTK4).

It's currently built upon a [Ghostty fork](https://github.com/Conobi/ghostty/tree/tililix-patches), and aims to be in the lineage of [Tilix](https://github.com/gnunn1/tilix). Thanks to those incredible projects!

We offer pretty cool features:

- A simple yet complete tiling UX, that works as expected
- Plenty of customization settings (themes, fonts, ligatures, notification sounds) in a simple UI
- A customizable shader API, that allows powerful customizations
- Animated pictures rendering on the Kitty protocol
- Clickable links, notifications, progress bars, clipboard handling
- A compressed scrollback that can easily hold millions of lines while staying searchable
- Context color, that allows you to easily differentiate each of your panes
- Per-pane profiles (you can use different profiles in the same tab!) and zoom
- A good CLI for scripting everything you want!

## Demo

[tililix-demo.webm](https://github.com/user-attachments/assets/fb48cf70-e517-4dc9-a792-eedc88afadbe)

## Install
> [!IMPORTANT]
> **Tililix needs GTK 4.16 and libadwaita 1.6 or newer.**  
> Both `x86_64` and `arm64` are supported, on Linux.

> [!NOTE]
> The apt and dnf repositories are signed with the key `7C57 B09E 53EB 0ECE E2C7 0578 027A FD31 F3F0 EA26`.

<details>
<summary><b>Debian 13, Ubuntu 26.04 and later</b></summary>

Add the repository once, then `apt` installs and upgrades Tililix like any other package:

```sh
sudo install -d -m 0755 /etc/apt/keyrings
sudo curl -fsSL https://tililix.cono.bi/gpg.key -o /etc/apt/keyrings/tililix.asc
sudo curl -fsSL https://tililix.cono.bi/tililix.sources -o /etc/apt/sources.list.d/tililix.sources
sudo apt update
sudo apt install tililix
```

</details>

<details>
<summary><b>Fedora 43 and later</b></summary>

Add the repository once, then `dnf` installs and upgrades Tililix like any other package:

```sh
sudo curl -fsSL https://tililix.cono.bi/tililix.repo -o /etc/yum.repos.d/tililix.repo
sudo dnf install tililix
```

The first install asks you to import the repository key: check that its fingerprint is the one above.

</details>

<details>
<summary><b>Flatpak</b></summary>

Download the bundle for your machine from the [latest release](https://github.com/Conobi/tililix/releases/latest), `tililix-<version>-x86_64.flatpak` or `tililix-<version>-aarch64.flatpak`, then install it from the folder you saved it in:

```sh
flatpak install --user --reinstall ./tililix-*.flatpak
```

The first install also fetches the GNOME runtime from Flathub. Install a newer bundle the same way to upgrade. Your shells still run on your system, not in the sandbox.

</details>

<details>
<summary><b>Arch Linux</b></summary>

Tililix is not on the AUR yet. Until then, every release carries its PKGBUILDs, for `x86_64` and `arm64`:

```sh
mkdir tililix-bin && cd tililix-bin
curl -fsSL -o PKGBUILD https://github.com/Conobi/tililix/releases/latest/download/PKGBUILD-tililix-bin
makepkg -si
```

`PKGBUILD-tililix` builds Tililix from source instead.

</details>

<details>
<summary><b>NixOS/Nix</b></summary>

```sh
nix run --accept-flake-config github:Conobi/tililix
```

Nix downloads Tililix ready-built from its binary cache, `tililix.cachix.org`, instead of compiling it.

If Nix prints `ignoring untrusted substituter`, your user is not trusted by the Nix daemon: Nix then compiles Tililix, which takes a few minutes. To use the cache anyway, add it once as root:

- On NixOS, in `configuration.nix`, then run `sudo nixos-rebuild switch`:

  ```nix
  nix.settings = {
    substituters = [ "https://tililix.cachix.org" ];
    trusted-public-keys = [ "tililix.cachix.org-1:M6Ef0+L1XHOi1j+uHvKqPCKkLoiqC0Gs6bz+QV2G0LA=" ];
  };
  ```

- Elsewhere, in `/etc/nix/nix.conf`, then run `sudo systemctl restart nix-daemon`:

  ```ini
  extra-substituters = https://tililix.cachix.org
  extra-trusted-public-keys = tililix.cachix.org-1:M6Ef0+L1XHOi1j+uHvKqPCKkLoiqC0Gs6bz+QV2G0LA=
  ```

</details>

<details>
<summary><b>Other Linux</b></summary>

Each release has a `tililix-<version>-<arch>-linux.tar.zst` (`x86_64` or `aarch64`) for any glibc at least as new as Debian 13's. `SHA256SUMS` lists every file attached to a release.

</details>

### Build from source

With [Nix](https://nixos.org/download/), `nix develop` provides the Rust, Zig and GTK versions the project is built and tested with:

```sh
git clone --recurse-submodules https://github.com/Conobi/tililix
cd tililix
nix develop -c cargo build --release
nix develop -c ./target/release/tililix
```

<details>
<summary>Without Nix</summary>

You need [rustup](https://rustup.rs) (it installs the Rust version the repo pins), [Zig 0.17](https://ziglang.org/download/) on your `PATH`, and the GTK development files:

```sh
# Debian, Ubuntu
sudo apt install build-essential gettext git pkgconf libadwaita-1-dev libgtk-4-dev \
  libcairo2-dev libfontconfig-dev libglib2.0-dev libgraphene-1.0-dev libharfbuzz-dev \
  libpango1.0-dev libwayland-dev
# Fedora
sudo dnf install gcc gcc-c++ gettext git pkgconf-pkg-config libadwaita-devel gtk4-devel \
  cairo-devel cairo-gobject-devel fontconfig-devel glib2-devel graphene-devel harfbuzz-devel \
  libepoxy-devel pango-devel wayland-devel
# Arch
sudo pacman -S base-devel gettext git gtk4 libadwaita
```

Then run the same `git clone` and `cargo build --release` as above.

</details>

The first build takes a few minutes, while Zig compiles libghostty-vt. This binary is in English only: the packages also install the translations.

## Why another terminal?

I wanted a terminal that works as expected directly, without requiring to read a documentation to know how to customize it. I really loved how simple Tilix was, but it had a huge technical debt. The Ghostty and Kitty projects are really interesting, but they aren't giving the best UX.

What I was looking for is a terminal that gives everything that a modern terminal could offer, but following the GNOME design principles. Here's how Tililix was born!

## AI contributions

Claude Code was used throughout the development, and the code probably feels a bit like it. My approach was to constrain the development to my usual good practices (complete specs, research, hard technical constraints for optimal performance, user feedback, etc). It took more than 4 months for the initial release, to ensure that it was ready to go.

It's not perfect at all, and my aim now is to reduce the size of the repo as much as possible, while retaining all of our nice features. You shouldn't find this software to be poorly designed nor sloppy; if you do, please report it as an issue as soon as possible.

## Translations

The initial translations were done with the help of LLMs, but I'd love to get the help of some humans here! I'll add a Weblate integration as soon as I can.

## What's next on the roadmap?

- [ ] Remove any bugs found, and improve performance
- [ ] Rework the test suite entirely
- [ ] Rework the implementation to have less plumbing, and a more modular design
- [ ] Clean up and reorganize the settings
- [ ] Integrate [Joshka's cell borders](https://www.joshka.net/cell-borders/)
- [ ] New protocol proposals, especially around the scrollback
- [ ] Bookmarks
- [ ] Memory optimization to reduce Tililix's footprint on your setup
- [ ] Customizable UI too
- [ ] Stop relying on ghostty-vt

## License

[MIT](LICENSE)
