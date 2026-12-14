#!/usr/bin/env bash
# A deploy job that reports its progress to the terminal (OSC 9;4) and holds it at 60 %.
printf '\e[1;36m=>\e[0m building demo-0.4.0.tar.gz\n'
printf '\e[1;36m=>\e[0m uploading to staging\n'
printf '\e[1;33m=>\e[0m running migrations (3/5)\n'
for _ in $(seq 1 24); do printf '\e]9;4;1;60\a'; sleep 5; done
