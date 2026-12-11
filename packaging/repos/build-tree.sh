#!/bin/sh
# Builds the signed apt and dnf tree for one release, inside the builder image.
#
# Environment: TILILIX_VERSION (X.Y.Z), TILILIX_PRIMARY_FPR (primary key fingerprint the secret key must
# belong to), TILILIX_BASE_URL (where the live tree is served), TILILIX_ALLOW_EMPTY=1 (first publish only:
# tolerate an absent live tree), TILILIX_RESIGN_ALL=1 (re-sign every rpm, after a key replacement).
# Directories: REPO_DIR (this directory), ASSETS_DIR (the release's packages), OUT_DIR (must be empty; gets
# the whole site), SECRETS_DIR (key.asc = signing subkey export, pass = its passphrase).
# CATCHUP_DIR (optional) holds one X.Y.Z subdirectory per older published release the live tree lacks; any of
# their packages may be absent (an older release without arm64).
# TILILIX_PUBKEY overrides the committed key, for tests.
set -eu

repo="${REPO_DIR:-/repo}"
assets="${ASSETS_DIR:-/assets}"
out="${OUT_DIR:-/out}"
secrets="${SECRETS_DIR:-/secrets}"
catchup="${TILILIX_CATCHUP_DIR:-/catchup}"
pubkey="${TILILIX_PUBKEY:-$repo/tililix.asc}"
version="${TILILIX_VERSION:?}"
primary="${TILILIX_PRIMARY_FPR:?}"
base="${TILILIX_BASE_URL:?}"
allow_empty="${TILILIX_ALLOW_EMPTY:-0}"
resign="${TILILIX_RESIGN_ALL:-0}"
py() { python3 -I "$repo/tililix_repo.py" "$@"; }

[ -z "$(ls -A "$out" 2> /dev/null)" ] || { echo "build-tree.sh: $out is not empty" >&2; exit 1; }
GNUPGHOME="$(mktemp -d)"
export GNUPGHOME
state="$(mktemp -d)"
trap 'gpgconf --kill gpg-agent > /dev/null 2>&1 || true; rm -rf "$GNUPGHOME" "$state"' EXIT

gpg --batch --pinentry-mode loopback --passphrase-file "$secrets/pass" --import "$secrets/key.asc" 2> /dev/null
subkey="$(py signing-subkey --primary "$primary")"
TILILIX_GPG_FPR="$subkey"
TILILIX_GPG_PASSFILE="$secrets/pass"
export TILILIX_GPG_FPR TILILIX_GPG_PASSFILE

tree="$out"
mkdir -p "$tree"
if [ "$allow_empty" = 1 ]; then
  py fetch --base "$base" --key "$pubkey" --tree "$tree" --state "$state" --allow-empty
else
  py fetch --base "$base" --key "$pubkey" --tree "$tree" --state "$state"
fi
# Older releases first, so every release that was published but never reached the site is brought back.
: > "$state/new-rpms"
if [ -d "$catchup" ]; then
  for dir in "$catchup"/*/; do
    [ -d "$dir" ] || continue
    old="$(basename "$dir")"
    py add --tree "$tree" --assets "$dir" --version "$old" --partial --new-rpms "$state/new-rpms.part"
    cat "$state/new-rpms.part" >> "$state/new-rpms"
  done
fi
py add --tree "$tree" --assets "$assets" --version "$version" --new-rpms "$state/new-rpms.part"
cat "$state/new-rpms.part" >> "$state/new-rpms"

sign_rpms() {
  mode="$1"
  shift
  [ "$#" -gt 0 ] || return 0
  rpmsign "$mode" --define "_gpg_path $GNUPGHOME" --define "_gpg_name $subkey!" \
    --define "_gpg_sign_cmd_extra_args --pinentry-mode loopback --passphrase-file $secrets/pass" "$@" > /dev/null
}
if [ "$resign" = 1 ]; then
  sign_rpms --resign "$tree"/rpm/*/*.rpm
else
  set --
  while IFS= read -r rpm_file; do set -- "$@" "$rpm_file"; done < "$state/new-rpms"
  sign_rpms --addsign "$@"
fi

py index --tree "$tree" --state "$state"
cp "$pubkey" "$tree/gpg.key"
cp "$repo/tililix.repo" "$repo/tililix.sources" "$tree/"
cp "$repo/_headers" "$repo/_redirects" "$tree/"
py check --tree "$tree" --key "$pubkey" --expect-version "$version"

db="$(mktemp -d)"
rpmkeys --dbpath "$db" --import "$pubkey"
for rpm_file in "$tree"/rpm/*/*.rpm; do
  rpmkeys --dbpath "$db" --checksig "$rpm_file" | grep -q 'signatures OK' ||
    { echo "build-tree.sh: $rpm_file is not signed with the committed key" >&2; exit 1; }
done
rm -rf "$db"
echo "build-tree.sh: $version ready in $out"
