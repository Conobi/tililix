#!/usr/bin/env bash
# Tests the bundle step of packaging/flatpak/build.sh with a stand-in builder, GNU time
# and `flatpak`: the bundle is named like the release asset and points installs at Flathub
# for the runtime.
# Usage: packaging/tests/flatpak-bundle.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail=0
app=bi.cono.tililix.Tililix
arch="$(uname -m)"

mkdir -p "$tmp/bin" "$tmp/asm"
: >"$tmp/asm/$app.yml"
# Stand-in flatpak-builder: lays out the files build.sh checks, the agent as a non-ELF file.
cat >"$tmp/builder" <<STUB
#!/bin/sh
for last; do :; done
build=\$(dirname "\$last")
for arg; do case "\$arg" in */build) build=\$arg ;; esac; done
f=\$build/files
mkdir -p "\$f/bin" "\$f/libexec" "\$f/share/metainfo" "\$f/share/licenses/$app" "\$f/share/terminfo/x"
touch "\$f/share/metainfo/$app.metainfo.xml" "\$f/share/licenses/$app/LICENSE" \\
  "\$f/share/licenses/$app/libcanberra.LGPL" "\$f/share/terminfo/x/xterm-tililix-256color" "\$f/libexec/tililix-agent"
printf '#!/bin/sh\n' >"\$f/bin/tililix"
chmod +x "\$f/bin/tililix" "\$f/libexec/tililix-agent"
STUB
# Stand-in GNU time: `time -v -o FILE CMD...` writes the two lines build.sh reads, then runs CMD.
cat >"$tmp/gnutime" <<'STUB'
#!/bin/sh
log=$3
shift 3
printf 'Elapsed (wall clock) time (h:mm:ss or m:ss): 0:01.00\nMaximum resident set size (kbytes): 2048\n' >"$log"
exec "$@"
STUB
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >>"%s/flatpak-args"\n' "$tmp" >"$tmp/bin/flatpak"
chmod +x "$tmp/builder" "$tmp/gnutime" "$tmp/bin/flatpak"

PATH="$tmp/bin:$PATH" FLATPAK_BUILDER="$tmp/builder" GNU_TIME="$tmp/gnutime" \
  "$root/packaging/flatpak/build.sh" "$tmp/asm" "$tmp/out" 1.2.3 >/dev/null
args="$(<"$tmp/flatpak-args")"
if [[ "$args" == *"build-bundle"* ]]; then echo "ok   a bundle is built"; else echo "FAIL no build-bundle call: $args"; fail=1; fi
if [[ "$args" == *"--runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo"* ]]; then
  echo "ok   the bundle names Flathub as the runtime repository"; else echo "FAIL no --runtime-repo: $args"; fail=1; fi
if [[ "$args" == *" $tmp/out/tililix-1.2.3-$arch.flatpak $app "* ]]; then echo "ok   the bundle is named like the release asset"; else
  echo "FAIL bundle name: $args"; fail=1; fi
# Without GNU time the build still works and reports its wall time.
rm -rf "$tmp/out2"
out2="$(PATH="$tmp/bin:$PATH" FLATPAK_BUILDER="$tmp/builder" GNU_TIME="$tmp/absent" \
  "$root/packaging/flatpak/build.sh" "$tmp/asm" "$tmp/out2" 1.2.3 2>/dev/null)"
if [[ "$out2" == *"wall time"* ]]; then echo "ok   no GNU time: the wall time is still reported"; else
  echo "FAIL no GNU time"; fail=1; fi
exit "$fail"
