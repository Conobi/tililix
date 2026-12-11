#!/bin/sh
# Builds the static host agent for this machine's architecture and prints the
# path of the binary on stdout (everything else goes to stderr).
#
#   scripts/build-agent.sh
#
# The musl std must be in the toolchain's sysroot: `rustup target add
# <arch>-unknown-linux-musl`, or a plain toolchain install that includes the
# musl `rust-std` component (the Flatpak: no rustup). Then nothing else is
# needed. Only when the sysroot lacks it, TILILIX_MUSL_STD may name an unpacked
# `rust-std-<triple>` component directory; a sysroot is assembled from the
# toolchain's own host libraries plus that directory.
#
# Environment: CARGO_TARGET_DIR, CARGO_NET_OFFLINE and TILILIX_VERSION are
# honoured as usual; TILILIX_MUSL_STD is described above.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
case "$(uname -m)" in
  x86_64) triple=x86_64-unknown-linux-musl ;;
  aarch64 | arm64) triple=aarch64-unknown-linux-musl ;;
  *) echo "build-agent: unsupported architecture $(uname -m)" >&2; exit 2 ;;
esac

sysroot=
cleanup() { [ -z "$sysroot" ] || rm -rf "$sysroot"; }
trap cleanup EXIT INT TERM

if [ -n "${TILILIX_MUSL_STD:-}" ]; then
  std_dir="$TILILIX_MUSL_STD/lib/rustlib/$triple"
  [ -d "$std_dir" ] || { echo "build-agent: $std_dir is not a directory" >&2; exit 2; }
  host_sysroot=$(rustc --print sysroot)
  sysroot=$(mktemp -d "${TMPDIR:-/tmp}/tililix-sysroot.XXXXXX")
  mkdir -p "$sysroot/lib/rustlib"
  for entry in "$host_sysroot"/lib/rustlib/*; do
    [ "$(basename "$entry")" = "$triple" ] || ln -s "$entry" "$sysroot/lib/rustlib/"
  done
  cp -R "$std_dir" "$sysroot/lib/rustlib/$triple"
  RUSTFLAGS="${RUSTFLAGS:-} --sysroot=$sysroot"
  export RUSTFLAGS
fi

(cd "$root" && cargo build --profile agent --locked -p tililix-agent --target "$triple") >&2
printf '%s\n' "${CARGO_TARGET_DIR:-$root/target}/$triple/agent/tililix-agent"
