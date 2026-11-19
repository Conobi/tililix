#!/usr/bin/env bash
# Installs Tililix from the public Cloudsmith repository the way the README tells
# users to, in a fresh container, and checks the installed version.
#
#   post-publish-install.sh deb|rpm
# Environment: CLOUDSMITH_WORKSPACE, CLOUDSMITH_REPO, CLOUDSMITH_KEY_URL (deb), VERSION
set -euo pipefail

format="${1:?usage: post-publish-install.sh deb|rpm}"
ws="${CLOUDSMITH_WORKSPACE:?}"
repo="${CLOUDSMITH_REPO:?}"
version="${VERSION:?}"

case "$format" in
  deb)
    key_url="${CLOUDSMITH_KEY_URL:?}"
    apt-get update -qq
    apt-get install -y -qq ca-certificates curl
    install -d -m 755 /etc/apt/keyrings
    curl -fsSL "$key_url" -o /etc/apt/keyrings/tililix.asc
    cat >/etc/apt/sources.list.d/tililix.sources <<EOT
Types: deb
URIs: https://dl.cloudsmith.io/public/${ws}/${repo}/deb/debian
Suites: any-version
Components: main
Signed-By: /etc/apt/keyrings/tililix.asc
EOT
    apt-get update -qq
    apt-get install -y -qq tililix
    installed="$(dpkg-query -W -f='${Version}' tililix)"
    [ "${installed%%-*}" = "$version" ] || { echo "installed $installed, expected $version" >&2; exit 1; }
    ;;
  rpm)
    dnf config-manager addrepo \
      --from-repofile="https://dl.cloudsmith.io/public/${ws}/${repo}/config.rpm.txt?distro=any-distro&codename=any-version"
    dnf install -y tililix
    installed="$(rpm -q --qf '%{VERSION}' tililix)"
    [ "$installed" = "$version" ] || { echo "installed $installed, expected $version" >&2; exit 1; }
    ;;
  *)
    echo "unknown format '$format'" >&2
    exit 2
    ;;
esac

tililix --version | grep -Fx "tililix ${version}"
echo "ok: ${format} ${version} installed from Cloudsmith"
