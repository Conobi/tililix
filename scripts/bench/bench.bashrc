# Shell for Tililix latency benchmarks. No user config. The prompt carries
# the marker the kit waits for and contains no lowercase letter, so it is
# never mistaken for echo. Bracketed paste is off so the prompt stays plain.
# The pane's load, if any, comes from the arguments:
#   bash --noprofile --rcfile bench.bashrc -i -s -- yes
unset PROMPT_COMMAND
HISTFILE=/dev/null
PS1='TILILIX_BENCH_MARKER$ '
PS2='> '
bind 'set enable-bracketed-paste off' 2>/dev/null
bind 'set bell-style none' 2>/dev/null
if [ "$#" -gt 0 ]; then
  "$@"
fi
