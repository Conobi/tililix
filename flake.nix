{
  description = "Tililix: pinned toolchain for building, packaging and testing";

  # CI uploads the package of every main commit and release here, so `nix run` downloads it instead
  # of building. Nix asks before using these settings, and only trusted users can add a cache this way.
  nixConfig = {
    extra-substituters = [ "https://tililix.cachix.org" ];
    extra-trusted-public-keys = [ "tililix.cachix.org-1:M6Ef0+L1XHOi1j+uHvKqPCKkLoiqC0Gs6bz+QV2G0LA=" ];
  };

  inputs = {
    # Ghostty's sources for the package, pinned to the submodule's commit (CI
    # checks they match): GitHub tarballs, which `nix run github:Conobi/tililix`
    # fetches, never carry submodules.
    ghostty = {
      url = "github:Conobi/ghostty/33372fd190b59b8dc9adac3228417d7dc191bf91";
      flake = false;
    };
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, rust-overlay, ghostty, ... }:
    let
      lib = nixpkgs.lib;
      systems = [ "x86_64-linux" "aarch64-linux" ];
      # The release number can only come from the environment, which flakes see
      # only with `--impure`: `TILILIX_VERSION=X.Y.Z nix build --impure .#tililix`.
      # A pure `nix build` silently yields `dev` (a pure evaluation cannot tell
      # whether the variable was set), so release builds must pass --impure.
      version =
        let v = builtins.getEnv "TILILIX_VERSION"; in if v == "" then "dev" else v;
      # YYYY-MM-DD of the source's last modification (the tag's commit for a release).
      releaseDate =
        let d = self.lastModifiedDate; in
        "${builtins.substring 0 4 d}-${builtins.substring 4 2 d}-${builtins.substring 6 2 d}";

      # Everything that depends on the system: pkgs, the package, the shell, checks, apps.
      perSystem = system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
          };
          sets = import ./packaging/nix/packages.nix pkgs;
          tililix = pkgs.callPackage ./packaging/nix/package.nix {
            src = self;
            inherit ghostty;
            zig = pkgs.zig_0_17;
            inherit version releaseDate;
          };
          smoke = import ./packaging/nix/smoke.nix { inherit pkgs self; };
          # The NixOS VM tests need /dev/kvm, which the arm runners lack: x86_64 only.
          hasVm = system == "x86_64-linux";
          vmChecks = lib.optionalAttrs hasVm
            (import ./packaging/nix/checks.nix { inherit pkgs tililix; });
          smokeVm = import ./packaging/nix/smoke-vm.nix { inherit pkgs tililix; };
          # The locales tililix-i18n's tests switch to. Nix's glibc never reads the
          # host's archive, so without this the tests depend on the machine.
          testLocales = pkgs.glibcLocales.override {
            allLocales = false;
            locales = [ "en_US.UTF-8/UTF-8" "fr_FR.UTF-8/UTF-8" "de_AT.UTF-8/UTF-8" ];
          };
        in
        {
          packages = { inherit tililix; default = tililix; };
          devShells.default = pkgs.mkShell {
            nativeBuildInputs = sets.tools;
            buildInputs = sets.libs;
            # build.rs looks at ZIG_PATH first; the shell's Zig is the pinned one.
            shellHook = ''
              export ZIG_PATH=${pkgs.zig_0_17}/bin/zig
              export SSL_CERT_FILE=${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt
              export LOCALE_ARCHIVE=${testLocales}/lib/locale/locale-archive
              # The renderer's GL tests load libEGL and libepoxy at run time and pick llvmpipe:
              # the pinned Mesa, so their images never depend on the machine's drivers.
              export LD_LIBRARY_PATH=${pkgs.libglvnd}/lib:${pkgs.libepoxy}/lib''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}
              export __EGL_VENDOR_LIBRARY_FILENAMES=${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json
            '';
          };
          checks = smoke.checks // vmChecks;
          # The host's rootless podman is used on purpose: it is not in runtimeInputs.
          apps = {
            smoke = smoke.app;
            package = {
              type = "app";
              program = "${pkgs.writeShellApplication {
                name = "tililix-package";
                runtimeInputs = with pkgs; [ git gnutar zstd coreutils gnused gawk ];
                text = ''exec ${./packaging/package.sh} "$@"'';
              }}/bin/tililix-package";
            };
          } // lib.optionalAttrs hasVm { smoke-vm = smokeVm.mkApp { inherit self system; }; };
        };

      forAll = attr: lib.genAttrs systems (system: (perSystem system).${attr});
    in
    {
      packages = forAll "packages";
      devShells = forAll "devShells";
      checks = forAll "checks";
      apps = forAll "apps";
    };
}
