#!/usr/bin/env bats

setup() {
  # shellcheck source=packaging/smoke/pkg-smoke.sh
  source "$BATS_TEST_DIRNAME/../pkg-smoke.sh"
  OS_RELEASE="$BATS_TEST_TMPDIR/os-release"
  export OS_RELEASE
}

os() { printf '%s\n' "$@" >"$OS_RELEASE"; }

@test "detect_family: debian, ubuntu, fedora, arch, manjaro" {
  os 'ID=debian'; [ "$(detect_family)" = debian ]
  os 'ID=ubuntu' 'ID_LIKE=debian'; [ "$(detect_family)" = debian ]
  os 'ID=fedora'; [ "$(detect_family)" = fedora ]
  os 'ID=arch'; [ "$(detect_family)" = arch ]
  os 'ID=manjaro' 'ID_LIKE=arch'; [ "$(detect_family)" = arch ]
}

@test "detect_family: refuses an unknown distribution" {
  os 'ID=plan9'
  run detect_family
  [ "$status" -ne 0 ]
}

@test "notice_dir: licence directory per family and package" {
  os 'ID=debian'; [ "$(notice_dir tililix)" = /usr/share/doc/tililix ]
  os 'ID=fedora'; [ "$(notice_dir tililix)" = /usr/share/licenses/tililix ]
  os 'ID=arch'; [ "$(notice_dir tililix)" = /usr/share/licenses/tililix ]
  os 'ID=arch'; [ "$(notice_dir tililix-bin)" = /usr/share/licenses/tililix-bin ]
}

@test "version_of_file: deb, rpm and arch names, both architectures" {
  [ "$(version_of_file /dist/tililix_1.2.3_amd64.deb)" = 1.2.3 ]
  [ "$(version_of_file /dist/tililix_1.2.3_arm64.deb)" = 1.2.3 ]
  [ "$(version_of_file tililix-1.2.3-1.x86_64.rpm)" = 1.2.3 ]
  [ "$(version_of_file tililix-1.2.3-1.aarch64.rpm)" = 1.2.3 ]
  [ "$(version_of_file tililix-bin-10.0.4-1-x86_64.pkg.tar.zst)" = 10.0.4 ]
}

@test "version_of_file: refuses a name without a version" {
  run version_of_file tililix-latest.deb
  [ "$status" -ne 0 ]
}

@test "require_container refuses without the driver's marker" {
  unset TILILIX_SMOKE_CONTAINER
  run require_container
  [ "$status" -ne 0 ]
  [[ "$output" == *"run.sh"* ]]
}

@test "require_container refuses a visible /dev/dri" {
  export TILILIX_SMOKE_CONTAINER=1 SMOKE_FS_ROOT="$BATS_TEST_TMPDIR/root"
  mkdir -p "$SMOKE_FS_ROOT/run" "$SMOKE_FS_ROOT/dev/dri"
  : >"$SMOKE_FS_ROOT/run/.containerenv"
  run require_container
  [ "$status" -ne 0 ]
  [[ "$output" == *"/dev/dri"* ]]
}

@test "require_container refuses a mounted host X11 socket" {
  export TILILIX_SMOKE_CONTAINER=1 SMOKE_FS_ROOT="$BATS_TEST_TMPDIR/root"
  mkdir -p "$SMOKE_FS_ROOT/run" "$SMOKE_FS_ROOT/tmp/.X11-unix"
  : >"$SMOKE_FS_ROOT/run/.containerenv"
  : >"$SMOKE_FS_ROOT/tmp/.X11-unix/X0"
  run require_container
  [ "$status" -ne 0 ]
  [[ "$output" == *"X11"* ]]
}

@test "require_container accepts a clean container" {
  export TILILIX_SMOKE_CONTAINER=1 SMOKE_FS_ROOT="$BATS_TEST_TMPDIR/root"
  mkdir -p "$SMOKE_FS_ROOT/run"
  : >"$SMOKE_FS_ROOT/run/.containerenv"
  run require_container
  [ "$status" -eq 0 ]
}

@test "session mode refuses without TILILIX_SMOKE_SESSION" {
  unset TILILIX_SMOKE_SESSION
  run bash "$BATS_TEST_DIRNAME/../pkg-smoke.sh" session x11
  [ "$status" -ne 0 ]
  [[ "$output" == *"TILILIX_SMOKE_SESSION"* ]]
}

@test "install mode refuses outside a container" {
  unset TILILIX_SMOKE_CONTAINER
  run bash "$BATS_TEST_DIRNAME/../pkg-smoke.sh" install --package /x --name tililix --version 1.0.0
  [ "$status" -ne 0 ]
}

@test "pick_compositor honours an explicit choice" {
  SMOKE_COMPOSITOR=cage run pick_compositor
  [ "$output" = cage ]
}

@test "mutter_flags passes only the flags the help lists" {
  help='Usage: mutter [OPTION] --headless --virtual-monitor=WxH --sm-disable --wayland'
  run mutter_flags "$help"
  [ "$status" -eq 0 ]
  [ "$output" = $'--wayland\n--sm-disable\n--headless' ]
}

@test "mutter_flags fails when the headless path is missing" {
  run mutter_flags 'Usage: mutter --wayland'
  [ "$status" -ne 0 ]
}

@test "require_display_number refuses an empty number" {
  run require_display_number "" /tmp/xvfb.log
  [ "$status" -ne 0 ]
  [[ "$output" == *"Xvfb"* ]]
}

@test "require_display_number accepts a number" {
  run require_display_number 99 /tmp/xvfb.log
  [ "$status" -eq 0 ]
}

@test "check_removed finds leftovers under /var and /opt" {
  export SMOKE_FS_ROOT="$BATS_TEST_TMPDIR/root"
  mkdir -p "$SMOKE_FS_ROOT"/{usr,etc,var/lib,opt}
  run check_removed
  [ "$status" -eq 0 ]
  : >"$SMOKE_FS_ROOT/opt/tililix-extra"
  run check_removed
  [ "$status" -ne 0 ]
  rm "$SMOKE_FS_ROOT/opt/tililix-extra"
  mkdir "$SMOKE_FS_ROOT/var/lib/tililix"
  run check_removed
  [ "$status" -ne 0 ]
  [[ "$output" == *"var/lib/tililix"* ]]
}

@test "check_removed ignores package databases, caches and logs" {
  export SMOKE_FS_ROOT="$BATS_TEST_TMPDIR/root"
  mkdir -p "$SMOKE_FS_ROOT"/{usr,etc,opt}
  for d in lib/dpkg/info lib/rpm lib/pacman/local lib/dnf cache log; do
    mkdir -p "$SMOKE_FS_ROOT/var/$d"
  done
  : >"$SMOKE_FS_ROOT/var/lib/dpkg/info/tililix.list"
  : >"$SMOKE_FS_ROOT/var/lib/pacman/local/tililix-1"
  : >"$SMOKE_FS_ROOT/var/log/tililix.log"
  : >"$SMOKE_FS_ROOT/var/cache/tililix"
  mkdir -p "$SMOKE_FS_ROOT/var/tmp/smoke-pkg.AbC123"
  : >"$SMOKE_FS_ROOT/var/tmp/smoke-pkg.AbC123/tililix_0.0.1_amd64.deb"
  run check_removed
  [ "$status" -eq 0 ]
}
