# NixOS VM smoke tests: the packaged Tililix on a real X11 session and on a
# cage (Wayland) kiosk. The display assertions are the container harness's own
# `pkg-smoke.sh session`, so both worlds check the same things.
{ pkgs, tililix }:
let
  lib = pkgs.lib;

  # pkg-smoke.sh finds probe-pane.sh next to itself: keep them together.
  smokeScripts = pkgs.runCommand "tililix-smoke-scripts" { } ''
    mkdir -p $out/libexec/tililix-smoke $out/bin
    cp ${../packaging/smoke/pkg-smoke.sh} $out/libexec/tililix-smoke/pkg-smoke.sh
    cp ${../packaging/smoke/probe-pane.sh} $out/libexec/tililix-smoke/probe-pane.sh
    chmod +x $out/libexec/tililix-smoke/*.sh
    ln -s $out/libexec/tililix-smoke/pkg-smoke.sh $out/bin/tililix-pkg-smoke
  '';

  common = {
    virtualisation.memorySize = 4096;
    virtualisation.cores = 2;
    virtualisation.resolution = { x = 1280; y = 800; };
    users.users.alice = { isNormalUser = true; uid = 1000; };
    hardware.graphics.enable = true;
    environment.sessionVariables.LIBGL_ALWAYS_SOFTWARE = "1";
    environment.systemPackages = [
      tililix
      smokeScripts
      pkgs.neovim
      pkgs.tmux
      pkgs.ncurses
      pkgs.mesa-demos
      pkgs.desktop-file-utils
      pkgs.appstream
      pkgs.dbus
      pkgs.coreutils
      pkgs.util-linux
    ];
  };

  x11Node = {
    services.xserver = {
      enable = true;
      windowManager.openbox.enable = true;
      displayManager.lightdm.enable = true;
    };
    services.displayManager = {
      autoLogin = { enable = true; user = "alice"; };
      defaultSession = "none+openbox";
    };
  };

  waylandNode = {
    services.cage = {
      enable = true;
      user = "alice";
      # The harness owns the lifetime of the client under test; cage only has
      # to stay up, so its own program is a no-op that never exits.
      program = toString (pkgs.writeShellScript "cage-idle" "exec ${pkgs.coreutils}/bin/sleep infinity");
      environment = {
        WLR_RENDERER = "pixman";
        WLR_NO_HARDWARE_CURSORS = "1";
      };
    };
  };

  # `tililix.version` is plan 3's `version`: X.Y.Z for `nix build --impure` with
  # TILILIX_VERSION set (release), "dev" for a pure build (--version prints `tililix dev`).
  versionCheck =
    if tililix.version == "dev" then ''
      assert out.startswith("tililix dev"), out
    '' else ''
      assert out == "tililix ${tililix.version}", out
    '';

  prelude = ''
    import shlex


    def as_alice(cmd):
        return "su - alice -c " + shlex.quote(cmd)


    start_all()
  '';

  staticChecks = ''
    out = machine.succeed(as_alice("tililix --version")).strip()
    ${versionCheck}
    machine.succeed(as_alice("tililix check"))

    real = machine.succeed(
        "f=$(readlink -f $(command -v tililix)); w=$(dirname $f)/.$(basename $f)-wrapped; "
        "if [ -e $w ]; then echo $w; else echo $f; fi"
    ).strip()
    machine.succeed(f"ldd {real} > /dev/null")
    machine.fail(f"ldd {real} | grep -q 'not found'")

    for path in [
        "bin/tililix",
        "share/applications/bi.cono.tililix.Tililix.desktop",
        "share/metainfo/bi.cono.tililix.Tililix.metainfo.xml",
        "share/icons/hicolor/scalable/apps/bi.cono.tililix.Tililix.svg",
        "share/icons/hicolor/symbolic/apps/bi.cono.tililix.Tililix-symbolic.svg",
        "share/terminfo/x/xterm-tililix-256color",
        "share/locale/fr/LC_MESSAGES/tililix.mo",
    ]:
        machine.succeed("test -e ${tililix}/" + path)

    machine.succeed(
        "desktop-file-validate ${tililix}/share/applications/bi.cono.tililix.Tililix.desktop"
    )
    machine.succeed(
        "appstreamcli validate --no-net "
        "${tililix}/share/metainfo/bi.cono.tililix.Tililix.metainfo.xml"
    )
    # TERMINFO_DIRS must reach the package's entry (spec: installing the package is enough).
    machine.succeed(as_alice("infocmp -x xterm-tililix-256color > /dev/null"))
  '';

  sessionEnv = "XDG_RUNTIME_DIR=/run/user/1000 TILILIX_SMOKE_SESSION=1 SMOKE_T_FIRST=240";

  x11Script = prelude + ''
    machine.wait_for_x()
    machine.wait_until_succeeds("pgrep -u alice -f bin/openbox", timeout=90)
  '' + staticChecks + ''
    machine.succeed(
        as_alice("${sessionEnv} DISPLAY=:0 XAUTHORITY=$HOME/.Xauthority dbus-run-session -- tililix-pkg-smoke session x11"),
        timeout=600,
    )
  '';

  waylandScript = prelude + ''
    machine.wait_for_unit("cage-tty1.service")
    machine.wait_for_file("/run/user/1000/wayland-0")
  '' + staticChecks + ''
    machine.succeed(
        as_alice(
            "${sessionEnv} WAYLAND_DISPLAY=wayland-0 "
            "dbus-run-session -- tililix-pkg-smoke session wayland"
        ),
        timeout=600,
    )
  '';
in
{
  mkTest = kind:
    pkgs.testers.runNixOSTest {
      name = "tililix-smoke-${kind}";
      globalTimeout = 1800;
      skipLint = true;
      nodes.machine = { ... }: lib.mkMerge [ common (if kind == "x11" then x11Node else waylandNode) ];
      testScript = if kind == "x11" then x11Script else waylandScript;
    };

  # `smoke-vm [x11|wayland|both] [--require-kvm]`: builds the VM checks when the
  # machine can run them, otherwise says why it did not.
  mkApp = { self, system }: {
    type = "app";
    program = toString (pkgs.writeShellScript "tililix-smoke-vm" ''
      set -euo pipefail
      which=both
      require=0
      for arg in "$@"; do
        case "$arg" in
          x11|wayland|both) which="$arg" ;;
          --require-kvm) require=1 ;;
          *) echo "usage: smoke-vm [x11|wayland|both] [--require-kvm]" >&2; exit 2 ;;
        esac
      done
      skip() {
        echo "smoke-vm: skipped: $1" >&2
        if [ "$require" = 1 ]; then exit 1; fi
        exit 0
      }
      [ -w /dev/kvm ] || skip "/dev/kvm is not writable (TCG would take hours)"
      features="$(nix config show system-features 2>/dev/null || nix show-config 2>/dev/null | sed -n 's/^system-features = //p')"
      # Two separate matches: one pattern cannot match two adjacent words.
      case " $features " in *" kvm "*) ;; *) skip "the Nix daemon lacks the kvm system feature" ;; esac
      case " $features " in *" nixos-test "*) ;; *) skip "the Nix daemon lacks the nixos-test system feature" ;; esac
      kinds="$which"
      if [ "$which" = both ]; then kinds="x11 wayland"; fi
      for kind in $kinds; do
        nix build --no-link -L "${self}#checks.${system}.smoke-$kind"
      done
    '');
  };
}
