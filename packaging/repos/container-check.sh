#!/bin/sh
# Inside a distro container: configure the repository the way the README tells users to, install tililix
# (or upgrade it from a package installed first), and check `tililix --version`.
# Environment: BASE (the served site root URL), VERSION (expected), PREV (file name under /prev, optional).
set -eu
base="${BASE:?}"
version="${VERSION:?}"
prev="${PREV:-}"
# os-release defines VERSION too: read ours first.
# shellcheck source=/dev/null
. /etc/os-release
production=https://tililix.cono.bi
key=/key.asc # the committed public key (mounted by check-install.sh)
# The Worker version switch is global, not instantaneous: wait for the new package to answer, with curl's own
# retry, then (at most six tries, ten seconds apart) for the served index to list it, since apt and dnf
# decide from the index and a lagging one must not look like a failed release.
await() { curl -A tililix-check -fsSI --retry 6 --retry-delay 10 --retry-all-errors -o /dev/null "$1"; }
listed() { # COMMAND that prints the index; succeeds once it names the new version
  for _ in 1 2 3 4 5 6; do
    if sh -c "$1" 2> /dev/null; then return 0; fi
    sleep 10
  done
  echo "the served index never listed $version" >&2
  return 1
}
# The stats Worker (packaging/stats) never counts a user agent containing "tililix-", so every request this
# check makes to the served site names itself: curl with -A, apt through its configuration, dnf below.
dnf() { command dnf --setopt=user_agent=tililix-check "$@"; }
# The key users are told to download must be exactly the committed one.
same_key() { [ "$(curl -A tililix-check -fsSL "$base/gpg.key" | sha256sum)" = "$(sha256sum < "$key")" ] || { echo "the served gpg.key is not the committed key" >&2; exit 1; }; }

case "$ID" in
  debian | ubuntu)
    export DEBIAN_FRONTEND=noninteractive
    printf 'Acquire::http::User-Agent "tililix-check";\nAcquire::https::User-Agent "tililix-check";\n' > /etc/apt/apt.conf.d/99tililix-check # both schemes
    arch="$(dpkg --print-architecture)"
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends ca-certificates curl
    if [ -n "$prev" ]; then
      apt-get install -y -qq "/prev/$prev"
      [ "$(dpkg-query -W -f='${Version}' tililix)" != "$version" ] || { echo "the previous package is already $version" >&2; exit 1; }
    fi
    await "$base/deb/pool/main/t/tililix/tililix_${version}_${arch}.deb"
    listed "curl -A tililix-check -fsSL '$base/deb/dists/stable/main/binary-$arch/Packages' | grep -qx 'Version: $version'"
    same_key
    install -d -m 0755 /etc/apt/keyrings
    curl -A tililix-check -fsSL "$base/gpg.key" -o /etc/apt/keyrings/tililix.asc
    curl -A tililix-check -fsSL "$base/tililix.sources" | sed "s|$production|$base|g" > /etc/apt/sources.list.d/tililix.sources
    apt-get update
    if [ -n "$prev" ]; then
      apt-get install -y --only-upgrade tililix
    else
      apt-get install -y tililix
    fi
    ;;
  fedora)
    arch="$(uname -m)"
    if [ -n "$prev" ]; then
      dnf install -y "/prev/$prev"
      [ "$(rpm -q --qf '%{VERSION}' tililix)" != "$version" ] || { echo "the previous package is already $version" >&2; exit 1; }
    fi
    await "$base/rpm/$arch/tililix-${version}-1.${arch}.rpm"
    listed "curl -A tililix-check -fsSL '$base/rpm/$arch/repodata/repomd.xml' | sed -n 's|.*<location href=\"\\(repodata/[0-9a-f]*-primary.xml.gz\\)\".*|\\1|p' | xargs -I{} curl -A tililix-check -fsSL '$base/rpm/$arch/{}' | gzip -dc | grep -q 'ver=\"$version\"'"
    same_key
    curl -A tililix-check -fsSL "$base/tililix.repo" | sed "s|$production|$base|g" > /etc/yum.repos.d/tililix.repo
    if [ -n "$prev" ]; then
      dnf upgrade -y --refresh tililix
    else
      dnf install -y tililix
    fi
    [ "$(rpm -qa 'gpg-pubkey*' | wc -l)" -ge 1 ] || { echo "dnf did not import the repository key" >&2; exit 1; }
    ;;
  *)
    echo "container-check.sh: unsupported distribution $ID" >&2
    exit 2
    ;;
esac

# runuser ships in util-linux, which minimal Fedora images lack.
command -v runuser > /dev/null || dnf install -y util-linux > /dev/null
got="$(runuser -u nobody -- env -i PATH=/usr/local/bin:/usr/bin:/bin HOME=/tmp tililix --version)"
[ "$got" = "tililix $version" ] || { echo "--version printed '$got', expected 'tililix $version'" >&2; exit 1; }
echo "ok: $ID $arch tililix $version${prev:+ (upgraded from $prev)}"
