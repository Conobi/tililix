#!/bin/sh
# Throwaway signing identity shaped like the production one (see gen-key.sh): an Ed25519 certify-only primary and one
# Ed25519 signing subkey, no expiry. DIR/pub.asc (public key), DIR/key.asc (signing subkey only, passphrase
# protected), DIR/pass. Prints the primary fingerprint. Made with gpg, not mnemonikey: the builder image, which
# runs this, carries no Go toolchain and should not gain one just for tests; the layout is what the builder checks.
set -eu
dir="$1"
mkdir -p "$dir"
chmod 700 "$dir"
GNUPGHOME="$(mktemp -d)"
export GNUPGHOME
trap 'gpgconf --kill gpg-agent >/dev/null 2>&1 || true; rm -rf "$GNUPGHOME"' EXIT
printf 'test-passphrase' > "$dir/pass"
g() { gpg --batch --pinentry-mode loopback --passphrase-file "$dir/pass" "$@"; }
g --quick-generate-key "Tililix Test <test@example.invalid>" ed25519 cert never 2>/dev/null
fpr="$(gpg --list-keys --with-colons | awk -F: '/^fpr/{print $10; exit}')"
g --quick-add-key "$fpr" ed25519 sign never 2>/dev/null
gpg --export --armor "$fpr" > "$dir/pub.asc"
g --export-secret-subkeys --armor "$fpr" > "$dir/key.asc"
echo "$fpr"
