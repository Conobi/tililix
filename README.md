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

Packages are attached to every [release](https://github.com/Conobi/tililix/releases/latest). Download the one for your system, then install it from the folder you saved it in. Upgrading works the same way, with the newer package.

### Debian 13, Ubuntu 26.04 and later

```sh
sudo apt install ./tililix_*_amd64.deb
```

### Fedora 43 and later

```sh
sudo dnf install ./tililix-*.x86_64.rpm
```

### NixOS and Nix

```sh
nix run github:Conobi/tililix
```

### Other Linux

Each release has a `tililix-<version>-x86_64-linux.tar.zst` for any glibc at least as new as Debian 13's. `SHA256SUMS` is attached to every release.

Tililix needs GTK 4.16 and libadwaita 1.6 or newer.

### Over SSH

Tililix sets `TERM=xterm-tililix-256color` when its terminfo entry is installed. To use it on a server:

```sh
infocmp -x xterm-tililix-256color | ssh HOST -- tic -x -
```

or set `TERM=xterm-256color` for that host (`SetEnv TERM=xterm-256color` in `~/.ssh/config`).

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
