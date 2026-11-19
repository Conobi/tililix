#!/usr/bin/env bats

setup() {
  # shellcheck source=packaging/smoke/lint.sh
  source "$BATS_TEST_DIRNAME/../lint.sh"
  ALLOW="$BATS_TEST_TMPDIR/allow.txt"
}

@test "allowed_tags lists only the asked tool's tags" {
  cat >"$ALLOW" <<'EOT'
# comment
lintian tag-a # why a
rpmlint tag-b # why b
lintian tag-c # why c
EOT
  run allowed_tags lintian "$ALLOW"
  [ "$status" -eq 0 ]
  [ "$output" = $'tag-a\ntag-c' ]
}

@test "validate_allow_file accepts a documented entry" {
  printf 'lintian tag-a # because\n' >"$ALLOW"
  run validate_allow_file "$ALLOW"
  [ "$status" -eq 0 ]
}

@test "validate_allow_file refuses an entry without a reason" {
  printf 'lintian tag-a\n' >"$ALLOW"
  run validate_allow_file "$ALLOW"
  [ "$status" -ne 0 ]
  [[ "$output" == *"tag-a"* ]]
}

@test "filter_namcap keeps only errors that are not allowed" {
  printf 'namcap static-zig-object # zig objects\n' >"$ALLOW"
  input=$'tililix E: static-zig-object found in /usr/bin/tililix\ntililix E: bad-thing here\ntililix W: just a warning\n'
  run filter_namcap "$ALLOW" <<<"$input"
  [ "$status" -eq 0 ]
  [ "$output" = "tililix E: bad-thing here" ]
}

@test "filter_namcap prints nothing when every error is allowed" {
  printf 'namcap bad-thing # known\n' >"$ALLOW"
  run filter_namcap "$ALLOW" <<<$'tililix E: bad-thing here\n'
  [ "$status" -eq 0 ]
  [ -z "$output" ]
}
