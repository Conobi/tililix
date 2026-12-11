#!/usr/bin/env bash
# Host-side smoke driver: one target, two podman runs.
#
#   run.sh TARGET [--display x11|wayland|both|none] [--no-lint] [--keep]
#
# TARGET: debian-13 ubuntu-26.04 ubuntu-26.10 fedora-43 fedora-44 arch-src arch-bin
# The package is taken from $TILILIX_DIST (default: <repo>/dist). On aarch64 the Arch targets
# have no prebuilt package: arch-build.sh first builds it from the release's rendered
# PKGBUILD-* (also in $TILILIX_DIST), then the same two phases run on the result.
# Phase 1 installs with the network on and is committed; phase 2 runs the
# committed image with --network=none (see the plan for why not unshare -n).
# The images this run created (and the base image if it pulled it) are removed
# at the end, also on failure; --keep leaves them for inspection.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=packaging/smoke/pkg-smoke.sh
source "$ROOT/packaging/smoke/pkg-smoke.sh"
# shellcheck source=packaging/build/common.sh
source "$ROOT/packaging/build/common.sh"

DIST="${TILILIX_DIST:-$ROOT/dist}"
PHASE_TIMEOUT="${SMOKE_PHASE_TIMEOUT:-2400}"
BUILD_TIMEOUT="${SMOKE_BUILD_TIMEOUT:-7200}" # tililix compiles Zig and Rust on arm

# Arch Linux has no official arm64 image. This is the community build of the Arch Linux ARM
# rootfs (pkgforge-dev/docker-archlinux, rebuilt daily from the signed ALARM packages), pinned
# by dated tag and digest. Third party and used only to test: it never renders or builds a
# published file (the PKGBUILDs are rendered on the official x86_64 image).
ALARM_IMAGE=ghcr.io/pkgforge-dev/archlinux:v2026.12.11@sha256:de64dee9c9d90ff49448d2c0890599dd283ddaac8138974f6cb81f22acda8eb6
machine="$(machine_arch)"

declare -A BASE=(
  [debian-13]=docker.io/library/debian:13
  [ubuntu-26.04]=docker.io/library/ubuntu:26.04
  [ubuntu-26.10]=docker.io/library/ubuntu:26.10
  [fedora-43]=docker.io/library/fedora:43
  [fedora-44]=docker.io/library/fedora:44
  [arch-src]=docker.io/library/archlinux:base
  [arch-bin]=docker.io/library/archlinux:base
)
if [ "$machine" = aarch64 ]; then BASE[arch-src]=$ALARM_IMAGE BASE[arch-bin]=$ALARM_IMAGE; fi
deb_glob="tililix_*_$(deb_arch).deb"
rpm_glob="tililix-*.$(rpm_arch).rpm"
declare -A GLOB=(
  [debian-13]="$deb_glob"
  [ubuntu-26.04]="$deb_glob"
  [ubuntu-26.10]="$deb_glob"
  [fedora-43]="$rpm_glob"
  [fedora-44]="$rpm_glob"
  [arch-src]="tililix-[0-9]*-$machine.pkg.tar.zst"
  [arch-bin]="tililix-bin-[0-9]*-$machine.pkg.tar.zst"
)
declare -A PKGNAME=(
  [debian-13]=tililix [ubuntu-26.04]=tililix [ubuntu-26.10]=tililix
  [fedora-43]=tililix [fedora-44]=tililix
  [arch-src]=tililix [arch-bin]=tililix-bin
)
# The spec's matrix: Wayland on Ubuntu 26.04 and Fedora 43 only.
declare -A DISPLAYS=(
  [debian-13]=x11 [ubuntu-26.04]=both [ubuntu-26.10]=x11
  [fedora-43]=both [fedora-44]=x11 [arch-src]=x11 [arch-bin]=x11
)
# The linters run once per built package, in its family's primary cell.
declare -A LINT=(
  [debian-13]=1 [fedora-43]=1 [arch-src]=1 [arch-bin]=1
)

usage() {
  echo "usage: run.sh TARGET [--display x11|wayland|both|none] [--no-lint] [--keep]" >&2
  echo "targets: ${!BASE[*]}" >&2
  exit 2
}

[ $# -ge 1 ] || usage
target="$1"
shift
[ -n "${BASE[$target]+x}" ] || usage
# Where the package comes from: the dist directory, or (Arch on aarch64) a build in the container.
build_first=0
if [ "$machine" = aarch64 ]; then
  case "$target" in arch-*) build_first=1 ;; esac
fi
display="${DISPLAYS[$target]}"
lint="${LINT[$target]:-0}"
keep=0
while [ $# -gt 0 ]; do
  case "$1" in
    --display) display="${2:?}"; shift 2 ;;
    --no-lint) lint=0; shift ;;
    --keep) keep=1; shift ;;
    *) usage ;;
  esac
done
case "$display" in x11 | wayland | both | none) ;; *) usage ;; esac

command -v podman >/dev/null 2>&1 || { echo "run.sh: podman not found" >&2; exit 2; }

# Container storage belongs on the bulky disk, not /home (CI sets the override).
graphroot="$(podman info --format '{{.Store.GraphRoot}}')"
case "$graphroot" in
  /home/*)
    [ "${SMOKE_ALLOW_HOME_STORAGE:-}" = 1 ] ||
      { echo "run.sh: podman graphroot $graphroot is under /home; move it off /home (SMOKE_ALLOW_HOME_STORAGE=1 overrides)" >&2; exit 2; }
    ;;
esac

# find_package: sets pkgfile and version from the one package matching GLOB in $DIST.
find_package() {
  local matches
  mapfile -t matches < <(compgen -G "$DIST/${GLOB[$target]}" || true)
  [ "${#matches[@]}" -eq 1 ] ||
    { echo "run.sh: expected exactly one ${GLOB[$target]} in $DIST, found ${#matches[@]}" >&2; exit 2; }
  pkgfile="$(basename "${matches[0]}")"
  version="$(version_of_file "$pkgfile")"
}
name="${PKGNAME[$target]}"
if [ "$build_first" = 0 ]; then find_package; fi

tag="tililix-smoke-$target-$$"
base_img="localhost/$tag-base"
done_img="localhost/$tag-installed"
upstream="${BASE[$target]}"
ctr="$tag"
# Only a base image this run pulled is removed again.
pulled=0
podman image exists "$upstream" || pulled=1

cleanup() {
  podman rm -f "$ctr" >/dev/null 2>&1 || true
  rm -rf "${authfile:-}" "${built:-}"
  if [ "$keep" = 0 ]; then
    podman rmi -f "$done_img" "$base_img" >/dev/null 2>&1 || true
    [ "$pulled" = 0 ] || podman rmi "$upstream" >/dev/null 2>&1 || true
    podman image prune -f --filter label=tililix.smoke >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

# Base images are public: pull anonymously, so a stale registry login in
# ~/.docker/config.json cannot fail the pull with "unauthorized".
authfile="$(mktemp)"
printf '{}\n' >"$authfile"

echo "== $target: display=$display, lint=$lint"
podman build --quiet --pull=newer --authfile "$authfile" -f "$ROOT/packaging/smoke/smoke.Containerfile" \
  --build-arg "BASE=$upstream" -t "$base_img" "$ROOT/packaging/smoke" >/dev/null

common=(--security-opt label=disable -e TILILIX_SMOKE_CONTAINER=1)
if [ "$build_first" = 1 ]; then
  echo "== build $name from PKGBUILD-$name (network on)"
  built="$(mktemp -d)"
  timeout "$BUILD_TIMEOUT" podman run --rm --pull=never "${common[@]}" \
    -v "$DIST:/dist:ro" -v "$ROOT/packaging:/packaging:ro" -v "$built:/out" \
    "$base_img" /packaging/smoke/arch-build.sh "$name"
  DIST="$built"
  find_package
fi
echo "== package: $pkgfile ($version)"

mounts=(-v "$DIST:/dist:ro" -v "$ROOT/packaging:/packaging:ro")
install_args=(install --package "/dist/$pkgfile" --name "$name" --version "$version")
[ "$lint" = 1 ] && install_args+=(--lint)

echo "== phase 1 (network on): install"
timeout "$PHASE_TIMEOUT" podman run --name "$ctr" --pull=never "${common[@]}" "${mounts[@]}" \
  "$base_img" /packaging/smoke/pkg-smoke.sh "${install_args[@]}"
podman commit --quiet "$ctr" "$done_img" >/dev/null
podman rm -f "$ctr" >/dev/null

echo "== phase 2 (network off): verify"
timeout "$PHASE_TIMEOUT" podman run --rm --network=none --pull=never "${common[@]}" "${mounts[@]}" \
  "$done_img" /packaging/smoke/pkg-smoke.sh verify --name "$name" --display "$display"

echo "PASS: $target"
