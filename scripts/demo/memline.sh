#!/usr/bin/env bash
# One line, refreshed every second: the lines journalctl printed (counted once) and the memory
# (VmRSS) of the Tililix process this shell runs in. Used by the search screenshot.
cd "$HOME" || exit 1
lines="$(journalctl --file logs/system.journal --no-pager | wc -l)"
pid=$$
while [ "$(cat "/proc/$pid/comm" 2>/dev/null)" != tililix ] && [ "$pid" -gt 1 ]; do
  pid="$(ps -o ppid= -p "$pid" | tr -d ' ')"
done
printf '\e[?25l\e[H\e[2J'
while :; do
  mb="$(awk '/^VmRSS:/ { print int($2 / 1024) }' "/proc/$pid/status")"
  printf '\r\e[K \e[1;36m\e[0m %'"'"'d lines in scrollback   \e[1;35m\e[0m %'"'"'d MB memory' "$lines" "$mb"
  sleep 1
done
