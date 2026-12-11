# The `smoke` flake app (host driver) and the script self-test check.
{ pkgs, self }:
let
  src = ./..;
in
{
  # Uses the host's podman: a Nix-store podman lacks the setuid newuidmap that
  # rootless mode needs outside NixOS. The driver derives the repository root
  # from its own path, so it runs from the flake source, whose store path holds
  # the same packaging/ tree the container mounts. The artifacts come from
  # $TILILIX_DIST, else ./dist of the caller's directory.
  app = {
    type = "app";
    program = toString (pkgs.writeShellScript "tililix-smoke" ''
      export PATH=${pkgs.lib.makeBinPath [ pkgs.coreutils pkgs.gnugrep pkgs.gawk pkgs.findutils ]}:$PATH
      export TILILIX_DIST="''${TILILIX_DIST:-$PWD/dist}"
      exec ${pkgs.bash}/bin/bash ${self}/packaging/smoke/run.sh "$@"
    '');
  };

  checks.smoke-script = pkgs.runCommand "smoke-script"
    { nativeBuildInputs = [ pkgs.bash pkgs.shellcheck pkgs.bats pkgs.gawk pkgs.coreutils pkgs.gnugrep pkgs.findutils ]; }
    ''
      cp -r ${src} packaging
      chmod -R u+w packaging
      shellcheck -x packaging/smoke/pkg-smoke.sh packaging/smoke/lint.sh packaging/smoke/run.sh packaging/smoke/probe-pane.sh packaging/smoke/arch-build.sh
      bats packaging/smoke/tests
      touch $out
    '';
}
