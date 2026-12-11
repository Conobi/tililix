#!/usr/bin/env bash
# Fails unless an empty store could fetch REF's tililix package, with nothing to build, using only the
# caches the runner's own nix.conf plus REF's flake nixConfig give it (--accept-flake-config).
# Run it where no cache was configured by other means (no cachix-action), or it proves nothing
# about nixConfig. Limits: a chroot store has no daemon, so Nix's rule that a non-trusted user may
# only use trusted-substituters is not exercised; a user's prompt or refusal is a separate matter.
# REF is github:OWNER/REPO/<40-hex commit>.
set -euo pipefail

ref="${1:?usage: check-cache-hit.sh github:OWNER/REPO/REV}"
ref_re='^github:[A-Za-z0-9._-]+/[A-Za-z0-9._-]+/[0-9a-f]{40}$'
if ! [[ $ref =~ $ref_re ]]; then
  echo "not a pinned github flake reference: $ref" >&2
  exit 2
fi

tmp="$(mktemp -d)"
# Nix leaves the store paths it fetched read-only, and a failed removal must not fail the check.
trap 'chmod -R u+w "$tmp" 2>/dev/null; rm -rf "$tmp" || echo "warning: could not remove $tmp" >&2' EXIT

# An empty chroot store: nothing is valid locally, so the dry run lists what would be fetched or built.
# --accept-flake-config applies the flake's nixConfig without the interactive prompt.
if ! log="$(nix build --dry-run --no-link --accept-flake-config --store "local?root=$tmp" "$ref#tililix" 2>&1)"; then
  printf '%s\n' "$log" >&2
  exit 1
fi
printf '%s\n' "$log"

if grep -q 'will be built' <<<"$log"; then
  echo "cache miss: Nix would build instead of download (cache not listed in nixConfig, wrong key, or push missing)." >&2
  exit 1
fi
if ! grep -q 'will be fetched' <<<"$log"; then
  echo "nothing to fetch: the clean-store check proved nothing." >&2
  exit 1
fi
echo "cache hit: $ref#tililix downloads, nothing to build."
