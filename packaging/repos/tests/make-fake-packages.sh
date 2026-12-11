#!/bin/sh
# The four release assets of version VERSION in DIR, each a one-script package whose
# `tililix --version` prints "tililix VERSION". Needs dpkg-deb and rpmbuild (the builder image).
set -eu
version="$1"
out="$2"
mkdir -p "$out"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
for arch in amd64 arm64; do
  root="$work/deb-$arch"
  mkdir -p "$root/DEBIAN" "$root/usr/bin"
  printf '#!/bin/sh\necho "tililix %s"\n' "$version" > "$root/usr/bin/tililix"
  chmod 755 "$root/usr/bin/tililix"
  printf 'Package: tililix\nVersion: %s\nArchitecture: %s\nMaintainer: Test <test@example.invalid>\nDescription: test package\n' \
    "$version" "$arch" > "$root/DEBIAN/control"
  dpkg-deb --root-owner-group --build "$root" "$out/tililix_${version}_${arch}.deb" > /dev/null
done
cat > "$work/t.spec" << EOT
%global debug_package %{nil}
Name: tililix
Version: $version
Release: 1
Summary: test package
License: MIT
AutoReqProv: no
%description
test package
%install
mkdir -p %{buildroot}/usr/bin
printf '#!/bin/sh\necho "tililix $version"\n' > %{buildroot}/usr/bin/tililix
chmod 755 %{buildroot}/usr/bin/tililix
%files
/usr/bin/tililix
EOT
for arch in x86_64 aarch64; do
  rpmbuild -bb --target "$arch" --define "_topdir $work/rpm-$arch" "$work/t.spec" > /dev/null 2>&1
  cp "$work/rpm-$arch/RPMS/$arch/tililix-$version-1.$arch.rpm" "$out/"
done
ls "$out"
