#!/usr/bin/env bash
# Records the terminal output the speed gate is judged on, one 4 MiB file per name.
#
#   record.sh OUT_DIR NAME...      names: see captures.toml next to this script
#
# The recordings stay on the machine that made them: they are large and hold its file names,
# processes and logs. captures.toml pins each by size and sha256, so a new recording needs a
# new pin. Output that is shorter than 4 MiB is repeated; longer output is cut.
set -euo pipefail
export LC_ALL=C.UTF-8 TERM=xterm-256color

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
size=$((4 << 20))
[ $# -ge 2 ] || { sed -n '2,9p' "${BASH_SOURCE[0]}" >&2; exit 2; }
mkdir -p "$1"
out="$(cd "$1" && pwd)"
shift
raw="$(mktemp -d)"
trap 'rm -rf -- "$raw"' EXIT

rust_files() { find "$root/crates" "$root/conformance" -name '*.rs' -not -path '*/ghostty/*' -not -path '*/target/*' | sort | head -300; }

# Runs a full-screen program on a private 24x80 pty; its keys come from stdin.
on_pty() { script -qec "stty rows 24 cols 80; $1" /dev/null; }

# Sends each argument as one key press, 20 a second, the whole list $1 times over.
keys() {
  local times="$1" i key
  shift
  for ((i = 0; i < times; i++)); do
    for key in "$@"; do printf '%b' "$key"; sleep 0.05; done
  done
}

# Man pages of the given languages, rendered as `man` shows them; an equal share of the file each.
man_pages() {
  local lang page charset
  for lang in "$@"; do
    while read -r page; do
      # As `man` does: pages are UTF-8, except old ones in Latin-1.
      charset=utf8
      zcat -f "$page" | iconv -f UTF-8 -t UTF-8 >/dev/null 2>&1 || charset=latin1
      zcat -f "$page" | groff -K "$charset" -Tutf8 -mandoc -P-c 2>/dev/null | col -bx || true
    done < <(find -L "/usr/share/man/$lang" -type f | sort | head -150) | head -c $((size / $#)) || true
  done
}

# Translated messages of installed programs; an equal share of the file per language.
catalogues() {
  local lang file
  for lang in "$@"; do
    while read -r file; do
      msgunfmt "$file" 2>/dev/null || true
    done < <(find "/usr/share/locale/$lang/LC_MESSAGES" -name '*.mo' | sort | head -120) | head -c $((size / $#)) || true
  done
}

# The tutorials Vim and Neovim ship in one language, as `cat` shows them: long runs of a single script.
tutors() {
  local file
  while read -r file; do
    if iconv -f UTF-8 -t UTF-8 "$file" >/dev/null 2>&1; then cat "$file"; fi
  done < <(find /usr/share/vim /usr/share/nvim -type f -not -name '*.json' \
    \( -path "*/nvim/*/tutor/$1/*" -o -path "*/tutor/tutor[12].$1" -o -path "*/tutor/tutor[12].$1_*" \) | sort)
}

record() {
  case "$1" in
    bat-256) rust_files | xargs -d '\n' env -u COLORTERM bat --color=always --paging=never --style=plain --wrap=never ;;
    bat-truecolor) rust_files | COLORTERM=truecolor xargs -d '\n' bat --color=always --paging=never --style=plain --wrap=never ;;
    git-log-p) git -C "$root" log -p --color=always -n 3000 ;;
    ls-la-R) ls -laR --color=always /usr/share/doc /usr/lib/python3* /usr/include ;;
    tree) tree -C /usr/share /usr/lib ;;
    eza-la-R) eza -la --color=always --git -R /usr/include /usr/share/icons ;;
    cargo-test-colour) (cd "$root" && cargo test -p tililix-engine --no-fail-fast --color=always -- --color=always) ;;
    plain-logs) cat /var/log/pacman.log ;;
    cjk-po-zh) catalogues zh_CN ;;
    cjk-po-ja) catalogues ja ;;
    cjk-po-ko) catalogues ko ;;
    cjk-man) man_pages zh_CN ja ko ;;
    accent-po) catalogues fr de es ;;
    accent-man) man_pages fr de es ;;
    text-ru) tutors ru ;;
    text-el) tutors el ;;
    text-ja) tutors ja ;;
    text-zh) tutors zh ;;
    man-ru) man_pages ru ;;
    vim-redraw)
      { sleep 1; keys 150 '\x06'; keys 100 '\x02'; printf ':q!\r'; } |
        on_pty "vim -u NONE -N -c 'syntax on' $root/crates/tililix-engine/src/storage/tables/mod.rs" ;;
    # Scrolling, tree view and sort order; a refresh every half second between the keys.
    htop-redraw)
      { sleep 1; keys 100 '\x1b[B' '\x1b[B' '\x1b[B' '\x1b[6~' '\x1b[A' t P '\x1b[6~' M T '\x1b[5~' '\x1b[H'; printf q; } |
        on_pty "htop -d 5" ;;
    # Boxes, graphs and lists redrawn in place ten times a second, with the list scrolled.
    btop-boxes)
      mkdir -p "$raw/config/btop"
      printf '%s\n' 'update_ms = 100' 'truecolor = True' 'rounded_corners = True' \
        'shown_boxes = "cpu mem net proc"' >"$raw/config/btop/btop.conf"
      { sleep 2; keys 200 '\x1b[B' '\x1b[B' '\x1b[B' '\x1b[6~' '\x1b[A' '\x1b[C' '\x1b[B' '\x1b[H'; printf q; } |
        XDG_CONFIG_HOME="$raw/config" on_pty btop ;;
    *) echo "record.sh: no recording named $1" >&2; return 2 ;;
  esac
}

for name in "$@"; do
  # Four times the size is kept at most, so an endless listing stops early.
  { record "$name" 2>/dev/null || [ $? = 141 ]; } | head -c $((4 * size)) >"$raw/one" || true
  case "$name" in
    vim-redraw | htop-redraw | btop-boxes) ;; # a pty already ends lines with CR LF
    *) sed -i 's/\r$//; s/$/\r/' "$raw/one" ;;
  esac
  unique=$(stat -c %s "$raw/one")
  [ "$unique" -gt 0 ] || { echo "record.sh: $name recorded nothing" >&2; exit 1; }
  cp "$raw/one" "$raw/all"
  while [ "$(stat -c %s "$raw/all")" -lt "$size" ]; do cat "$raw/one" >>"$raw/all"; done
  head -c "$size" "$raw/all" >"$out/$name.4m"
  echo "$name: $unique bytes before repeating or cutting, sha256 $(sha256sum "$out/$name.4m" | cut -d' ' -f1)"
done
