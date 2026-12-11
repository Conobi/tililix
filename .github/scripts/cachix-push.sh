#!/usr/bin/env bash
# Builds the pure tililix package of one pushed revision through its github: flake reference (the
# store path `nix run github:OWNER/REPO` computes; an --impure release build never matches it),
# uploads it to Cachix and optionally pins it. Proving that a clean store downloads it is
# check-cache-hit.sh's job, run separately on a runner that never saw the push configuration.
#
# usage: cachix-push.sh REV [PIN]
#   REV   40-hex commit already on GitHub
#   PIN   pin name, kept forever; "-<arch>-linux" is appended so both arches pin separately
# env: GITHUB_REPOSITORY (required), CACHIX_CACHE (default tililix), CACHIX_AUTH_TOKEN (cachix only).
set -euo pipefail

rev="${1:?usage: cachix-push.sh REV [PIN]}"
pin="${2:-}"
repo="${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}"
cache="${CACHIX_CACHE:-tililix}"

die() { echo "cachix-push: $*" >&2; exit 2; }
[[ $rev =~ ^[0-9a-f]{40}$ ]] || die "REV must be a 40-hex commit"
[[ $repo =~ ^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$ ]] || die "bad GITHUB_REPOSITORY"
[[ $cache =~ ^[a-z0-9-]+$ ]] || die "bad cache name"
[[ -z $pin || $pin =~ ^[A-Za-z0-9._-]+$ ]] || die "bad pin name"

ref="github:$repo/$rev"
# The build never needs the token; keep it out of the evaluator and the build's environment.
out="$(env -u CACHIX_AUTH_TOKEN -u TILILIX_VERSION nix build --no-link --print-out-paths -L "$ref#tililix")"
[[ $out =~ ^/nix/store/[a-z0-9]{32}-[^[:space:]]+$ ]] || die "unexpected build output: $out"

cachix push "$cache" "$out"
if [[ -n $pin ]]; then
  cachix pin "$cache" "$pin-$(uname -m)-linux" "$out"
fi

{
  echo "### Cachix push ($(uname -m)-linux)"
  echo
  echo "- revision: \`$rev\`"
  echo "- output: \`$out\`"
  echo "- closure (NAR bytes, all paths): $(env -u CACHIX_AUTH_TOKEN nix path-info -S "$out" | cut -f2)"
} >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
