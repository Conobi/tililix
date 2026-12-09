#!/usr/bin/env bats
# run.sh picks the package glob for the machine and keeps the Arch cells on x86_64.

setup() {
  bin="$BATS_TEST_TMPDIR/bin"
  mkdir "$bin"
  printf '#!/bin/sh\necho "$FAKE_UNAME_M"\n' >"$bin/uname"
  printf '#!/bin/sh\nexit 0\n' >"$bin/podman"
  chmod +x "$bin/uname" "$bin/podman"
  export PATH="$bin:$PATH"
  RUN="$BATS_TEST_DIRNAME/../run.sh"
}

@test "an Arch cell refuses on aarch64" {
  FAKE_UNAME_M=aarch64 run bash "$RUN" arch-src
  [ "$status" -eq 2 ]
  [[ "$output" == *"x86_64 only"* ]]
}

@test "the arm64 deb is the one a Debian cell looks for" {
  mkdir "$BATS_TEST_TMPDIR/dist"
  : >"$BATS_TEST_TMPDIR/dist/tililix_1.2.3_amd64.deb"
  FAKE_UNAME_M=aarch64 TILILIX_DIST="$BATS_TEST_TMPDIR/dist" SMOKE_ALLOW_HOME_STORAGE=1 \
    run bash "$RUN" debian-13
  [ "$status" -eq 2 ]
  [[ "$output" == *"tililix_*_arm64.deb"* ]]
}
