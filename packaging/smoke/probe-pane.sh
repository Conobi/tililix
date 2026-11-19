#!/bin/sh
# Runs inside a Tililix pane. Reports, on the FIFO given as $1, what this
# terminal's terminfo entry says and what two real programs make of it:
# Neovim (does its TUI enable 24-bit colour?) and tmux (capabilities from `tmux info`).
# COLORTERM is removed for both so only terminfo can answer. Everything is
# written to the FIFO in one go (timeout --foreground: a background process
# group is stopped when it reads the terminal), so the reader never sees a half result.
set -u
out=$1
work=$(mktemp -d) || exit 1
trap 'rm -rf "$work"' EXIT INT TERM
result=$work/result
: >"$result"
say() { printf '%s\n' "$1" >>"$result"; }

say "term=$TERM"
if infocmp -x -1 "$TERM" >"$work/ic" 2>"$work/ic.err"; then say "infocmp=ok"; else say "infocmp=fail"; fi
has() { if grep -Eq "^[[:space:]]+$1[,=]" "$work/ic"; then say "$2=1"; else say "$2=0"; fi; }
has Smulx smulx
has Setulc setulc
has Sync sync
has '(Tc|RGB)' truecolor

if command -v nvim >/dev/null 2>&1; then
  cat >"$work/probe.lua" <<'EOF'
-- Neovim 0.12 settles 'termguicolors' shortly after the UI attaches.
vim.defer_fn(function()
  local ui = vim.api.nvim_list_uis()[1] or {}
  local f = assert(io.open(os.getenv("PROBE_NVIM_OUT"), "w"))
  f:write(tostring(ui.rgb))
  f:close()
  vim.cmd("qa!")
end, 1500)
EOF
  PROBE_NVIM_OUT=$work/nvim timeout --foreground 30 env -u COLORTERM nvim -u NONE -i NONE -n \
    -c "autocmd UIEnter * ++once luafile $work/probe.lua" || true
  say "nvim_rgb=$(cat "$work/nvim" 2>/dev/null || echo missing)"
else
  say "nvim_rgb=absent"
fi

if command -v tmux >/dev/null 2>&1; then
  # `tmux info` lists the capabilities tmux read from this TERM's terminfo entry
  # (client_termfeatures only reflects terminal-features, not terminfo).
  TMUX_TMPDIR=$work timeout --foreground 30 env -u COLORTERM -u TMUX tmux -f /dev/null new-session -s smoke \
    "tmux display-message -p '#{client_termname}' >'$work/tmux'; tmux info >'$work/tmuxinfo'; tmux kill-server" || true
  say "tmux_term=$(cat "$work/tmux" 2>/dev/null || echo missing)"
  tmux_has() {
    if grep -Eq "$1" "$work/tmuxinfo" 2>/dev/null; then say "$2=1"; else say "$2=0"; fi
  }
  tmux_has '[0-9]+: Tc: \(flag\) true|[0-9]+: RGB: \(flag\) true' tmux_rgb
  tmux_has '[0-9]+: Smulx: \(string\)' tmux_smulx
  tmux_has '[0-9]+: Setulc: \(string\)' tmux_setulc
  tmux_has '[0-9]+: Sync: \(string\)' tmux_sync
else
  say "tmux_term=absent"
fi

cat "$result" >"$out"
