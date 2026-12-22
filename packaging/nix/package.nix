# Tililix built from source: Rust workspace plus libghostty-vt (Zig, offline).
# `ghostty` is the Ghostty source tree, copied in place of the submodule, which
# `src` may lack; `version` is X.Y.Z, or "dev" for an
# untagged build (TILILIX_VERSION is then left unset: the binary reports `dev`).
# `releaseDate` (YYYY-MM-DD, the flake's last-modified day) dates the metainfo's
# release entry; a dev build writes none.
# No -Dcpu here: build.rs already passes -Dcpu=baseline.
{ lib, stdenv, rustPlatform, zig, cacert, pkg-config, wrapGAppsHook4, gettext
, ncurses, python3, rustc, desktop-file-utils, appstream, glib, gtk4, libadwaita, pango
, cairo, graphene, harfbuzz, fontconfig, wayland, libepoxy, libglvnd
, libcanberra, src, ghostty, version, releaseDate }:

assert lib.assertMsg (version == "dev" || builtins.match "[0-9]+\\.[0-9]+\\.[0-9]+" version != null)
  "version must be X.Y.Z or dev, got ${version}";

let
  # Zig packages of libghostty-vt, fetched once (fixed output) with the fork's
  # own helper so the build itself is offline; handed to build.rs through
  # TILILIX_ZIG_SYSTEM_DIR.
  zigDeps = stdenv.mkDerivation {
    name = "tililix-zig-deps";
    src = ghostty;
    nativeBuildInputs = [ zig cacert ];
    dontConfigure = true;
    dontFixup = true;
    SSL_CERT_FILE = "${cacert}/etc/ssl/certs/ca-bundle.crt";
    buildPhase = ''
      export ZIG_GLOBAL_CACHE_DIR="$TMPDIR/zig-cache"
      sh nix/build-support/fetch-zig-cache.sh deps/libghostty-vt.txt
    '';
    installPhase = ''
      cp -r "$ZIG_GLOBAL_CACHE_DIR/p" "$out"
    '';
    outputHashMode = "recursive";
    outputHashAlgo = "sha256";
    outputHash = "sha256-esU273Hc2wlU9qZZPk7xa1DGFpw0pPJDCkLGS5SolwY=";
  };
in
rustPlatform.buildRustPackage {
  pname = "tililix";
  inherit version src;
  cargoLock.lockFile = ../../Cargo.lock;

  postUnpack = ''
    rm -rf "$sourceRoot/crates/tililix-vt/ghostty"
    cp -r ${ghostty} "$sourceRoot/crates/tililix-vt/ghostty"
    chmod -R u+w "$sourceRoot/crates/tililix-vt/ghostty"
  '';

  # cargo drives libghostty-vt's Zig build from build.rs, so Zig is only a tool.
  nativeBuildInputs = [
    zig pkg-config wrapGAppsHook4 gettext ncurses desktop-file-utils appstream
    glib.dev (python3.withPackages (ps: [ ps.polib ]))
  ];
  buildInputs = [ gtk4 libadwaita pango cairo glib graphene harfbuzz fontconfig wayland libepoxy ];

  # Profile-guided (scripts/pgo.sh), in place of cargoBuildHook: the trainer and the app must
  # be built by the same cargo calls. A release package never ships without the profile.
  buildPhase = ''
    runHook preBuild
    # As cargoBuildHook does: stdenv strips.
    export CARGO_PROFILE_RELEASE_STRIP=false
    patchShebangs scripts/pgo.sh
    scripts/pgo.sh build -j "$NIX_BUILD_CORES" --offline \
      --target ${stdenv.hostPlatform.rust.rustcTargetSpec}
    runHook postBuild
  '';

  # nixpkgs' zig puts build phases on the Zig hook; cargo drives the Zig build.
  dontUseZigBuild = true;
  dontUseZigCheck = true;
  dontUseZigInstall = true;

  # An empty TILILIX_VERSION is a build error, so a dev build sets none.
  env = lib.optionalAttrs (version != "dev") { TILILIX_VERSION = version; } // {
    ZIG_PATH = "${zig}/bin/zig";
    TILILIX_ZIG_SYSTEM_DIR = "${zigDeps}";
    TILILIX_PGO = "require";
    # The llvm-profdata of the LLVM that nixpkgs' rustc is built with.
    TILILIX_LLVM_PROFDATA = "${rustc.llvmPackages.llvm}/bin/llvm-profdata";
  };

  # Zig 0.17 wants an empty, writable global cache next to --system.
  preBuild = ''
    export ZIG_GLOBAL_CACHE_DIR="$TMPDIR/zig-global-cache"
    mkdir -p "$ZIG_GLOBAL_CACHE_DIR"
  '';

  doCheck = false; # the tests need a display

  # stage.sh wipes its prefix, so it fills a scratch tree that is copied over
  # the binary cargo already installed.
  postInstall = ''
    export TILILIX_RELEASE_DATE=${if version == "dev" then "1970-01-01" else releaseDate}
    patchShebangs scripts/i18n
    bash packaging/build/stage.sh --dest "$TMPDIR/stage" --prefix . --licdir share/doc/tililix \
      ${lib.optionalString (version == "dev") "--dev"}
    cp -r --no-preserve=mode "$TMPDIR/stage/share" "$out/share"
  '';

  # Sounds and EGL are opened at run time.
  preFixup = ''
    gappsWrapperArgs+=(--prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ libcanberra libepoxy libglvnd ]})
  '';

  meta = {
    description = "Fast, customizable tiling terminal";
    homepage = "https://github.com/Conobi/tililix";
    license = lib.licenses.mit;
    mainProgram = "tililix";
    platforms = [ "x86_64-linux" "aarch64-linux" ];
  };
}
