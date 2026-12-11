#!/usr/bin/env bash
# The demo's `production` tab: a fake migration that reports OSC 9;4 progress, then an OSC 777
# notification. It waits for one line on $DEMO_TMP/migrate.fifo, so the recorder decides when it
# starts (the tab was just clicked); the notification then fires on its own, whichever tab is shown.
set -euo pipefail
fifo="$DEMO_TMP/migrate.fifo"
printf '\e[1;36m~\e[0m \e[1;35m❯\e[0m ./migrate --env production\n'
read -r _ <"$fifo"
steps=(0001_create_users 0002_add_sessions 0003_index_events 0004_split_orders 0005_backfill_slugs 0006_drop_legacy 0007_vacuum_events)
for i in "${!steps[@]}"; do
  printf '\e]9;4;1;%d\a' $(( i * 100 / 7 ))
  printf 'Applying %s … \e[1;32mok\e[0m\n' "${steps[$i]}"
  sleep 0.7
done
printf '\e]9;4;1;100\a'
sleep 0.1
printf '\e]9;4;0\a'
printf '\e]777;notify;Migration;Fully done.\a'
exec bash
