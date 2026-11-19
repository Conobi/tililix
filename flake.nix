{
  description = "Tililix: pinned toolchain for building, packaging and testing";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, rust-overlay, ... }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };
      sets = import ./nix/packages.nix pkgs;
    in
    {
      devShells.${system}.default = pkgs.mkShell {
        nativeBuildInputs = sets.tools;
        buildInputs = sets.libs;
        # build.rs looks at ZIG_PATH first; the shell's Zig is the pinned one.
        shellHook = ''
          export ZIG_PATH=${pkgs.zig_0_17}/bin/zig
          export SSL_CERT_FILE=${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt
        '';
      };
    };
}
