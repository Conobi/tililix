#!/bin/sh
# Key ceremony, run once on an offline machine. Creates, in the empty directory DIR:
#   public.asc          the public key (commit it as tililix.asc)
#   signing-subkey.asc  the signing subkey alone, passphrase-protected, for the GPG_SIGNING_KEY secret
#   revocation.asc      the revocation certificate (keep offline, on other media)
# The key is derived by mnemonikey (v1.0.0, github.com/kklash/mnemonikey) from a 14-word recovery phrase:
# Ed25519 primary, certify-only, plus one Ed25519 signing subkey, neither with an expiry (an expiry extension
# would change the public key users already downloaded and break their sources). The words are printed to the
# terminal once, for the owner to copy on paper; the master secret and the words are never written to a file,
# the master only lives in a temporary GNUPGHOME deleted on exit. gpg asks for the subkey passphrase;
# TILILIX_KEY_PASSFILE (tests only) answers it from a file instead. MNEMONIKEY names the binary (default:
# mnemonikey on PATH).
set -eu
# Every file it writes is private: the subkey file is passphrase-protected, but still nobody else's to read.
umask 077
dir="$1"
mnemonikey="${MNEMONIKEY:-mnemonikey}"
command -v "$mnemonikey" > /dev/null || { echo "gen-key.sh: $mnemonikey not found (set MNEMONIKEY)" >&2; exit 1; }
[ -z "$(ls -A "$dir" 2> /dev/null)" ] || { echo "gen-key.sh: $dir must be empty" >&2; exit 1; }
mkdir -p "$dir"
chmod 700 "$dir"
GNUPGHOME="$(mktemp -d)"
export GNUPGHOME
trap 'gpgconf --kill gpg-agent > /dev/null 2>&1 || true; rm -rf "$GNUPGHOME"' EXIT
g() {
  if [ -n "${TILILIX_KEY_PASSFILE:-}" ]; then
    gpg --batch --pinentry-mode loopback --passphrase-file "$TILILIX_KEY_PASSFILE" "$@"
  else
    gpg "$@"
  fi
}
# The secret keys go through a pipe into the temporary keyring; the words stay on the terminal (stderr).
"$mnemonikey" generate -name "Tililix Packages" -email packages@cono.bi -only master,signing |
  gpg --batch --quiet --import 2> /dev/null
fpr="$(gpg --list-secret-keys --with-colons | awk -F: '/^fpr/{print $10; exit}')"
[ -n "$fpr" ] || { echo "gen-key.sh: mnemonikey produced no key" >&2; exit 1; }
# Revoke before protecting: the master is unprotected here and gone when the script ends. gpg refuses
# --gen-revoke with --batch, so its prompts are answered through --command-fd: confirm, reason 0, no text, confirm.
printf 'y\n0\n\ny\n' | gpg --no-tty --pinentry-mode loopback --command-fd 0 --output "$dir/revocation.asc" \
  --armor --gen-revoke "$fpr" > /dev/null 2>&1
[ -s "$dir/revocation.asc" ] || { echo "gen-key.sh: no revocation certificate" >&2; exit 1; }
g --quiet --passwd "$fpr"
gpg --export --armor "$fpr" > "$dir/public.asc"
g --export-secret-subkeys --armor "$fpr" > "$dir/signing-subkey.asc"
echo "Primary fingerprint (GPG_FINGERPRINT):"
echo "$fpr"
echo "For the README:"
echo "$fpr" | sed 's/\(....\)/\1 /g; s/ $//'
