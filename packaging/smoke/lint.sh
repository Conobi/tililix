#!/usr/bin/env bash
# Runs the format's linter on a built package. Errors fail the run unless the
# finding is listed, with a reason, in packaging/lint-allow.txt.
#
#   lint.sh deb|rpm|arch PACKAGE_FILE ALLOW_FILE
set -Eeuo pipefail

# allowed_tags TOOL ALLOW_FILE: the tags allowed for TOOL, one per line.
allowed_tags() {
  awk -v tool="$1" '/^[[:space:]]*#/ || NF == 0 { next } $1 == tool { print $2 }' "$2"
}

# validate_allow_file ALLOW_FILE: every entry needs "# reason"; names the offenders.
validate_allow_file() {
  local bad
  bad="$(awk '/^[[:space:]]*#/ || NF == 0 { next } !/#[[:space:]]*[^[:space:]]/ { print }' "$1")"
  if [ -n "$bad" ]; then
    printf 'lint-allow: entries without a reason:\n%s\n' "$bad" >&2
    return 1
  fi
}

# filter_namcap ALLOW_FILE: reads namcap output on stdin, prints the error lines
# that contain no allowed text.
filter_namcap() {
  local allow="$1" line tag allowed
  mapfile -t allowed < <(allowed_tags namcap "$allow")
  while IFS= read -r line; do
    [[ "$line" == *" E: "* ]] || continue
    for tag in "${allowed[@]}"; do
      [[ -n "$tag" && "$line" == *"$tag"* ]] && continue 2
    done
    printf '%s\n' "$line"
  done
}

lint_deb() {
  local file="$1" allow="$2" tags
  tags="$(allowed_tags lintian "$allow" | paste -sd, -)"
  lintian --fail-on error --display-info ${tags:+--suppress-tags "$tags"} "$file"
}

lint_rpm() {
  local file="$1" allow="$2" cfg
  cfg="$(mktemp)"
  # EXIT, not RETURN: set -e leaves the shell without returning. lint.sh runs
  # as its own process, and $cfg is expanded now since it is local.
  # shellcheck disable=SC2064
  trap "rm -f '$cfg'" EXIT
  {
    printf 'Filters = [\n'
    allowed_tags rpmlint "$allow" | sed 's/.*/  "&",/'
    printf ']\n'
  } >"$cfg"
  rpmlint --config "$cfg" "$file"
}

lint_arch() {
  local file="$1" allow="$2" out remaining
  out="$(namcap "$file" 2>&1 || true)"
  printf '%s\n' "$out"
  remaining="$(filter_namcap "$allow" <<<"$out")"
  if [ -n "$remaining" ]; then
    printf 'namcap errors not in the allow-list:\n%s\n' "$remaining" >&2
    return 1
  fi
}

lint_main() {
  [ $# -eq 3 ] || { echo "usage: lint.sh deb|rpm|arch FILE ALLOW_FILE" >&2; return 2; }
  validate_allow_file "$3"
  case "$1" in
    deb) lint_deb "$2" "$3" ;;
    rpm) lint_rpm "$2" "$3" ;;
    arch) lint_arch "$2" "$3" ;;
    *) echo "lint.sh: unknown format '$1'" >&2; return 2 ;;
  esac
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  lint_main "$@"
fi
