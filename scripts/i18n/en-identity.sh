#!/usr/bin/env bash
# Compiles the identity English catalogue (every msgstr = its msgid) from the
# template, so LANGUAGE=en:fr shows English instead of falling through to the
# next language. The one implementation used by the dev build and packaging.
#
# Usage: scripts/i18n/en-identity.sh <pot> <locale dir>
# Writes <locale dir>/en/LC_MESSAGES/tililix.mo. Exit 2: usage, 3: gettext
# tools missing, 1: a tool failed.
set -euo pipefail

if [ $# -ne 2 ]; then
  echo "usage: en-identity.sh <pot> <locale dir>" >&2
  exit 2
fi
POT="$1"
DEST="$2/en/LC_MESSAGES"
for tool in msgen msgcat msgfmt; do
  command -v "$tool" >/dev/null 2>&1 || {
    echo "en-identity: $tool not found" >&2
    exit 3
  }
done

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
cat >"$WORK/header.po" <<'HEADER'
msgid ""
msgstr ""
"Project-Id-Version: tililix\n"
"PO-Revision-Date: 2026-10-19 00:00+0000\n"
"Last-Translator: en-identity.sh\n"
"Language-Team: none\n"
"Language: en\n"
"MIME-Version: 1.0\n"
"Content-Type: text/plain; charset=UTF-8\n"
"Content-Transfer-Encoding: 8bit\n"
"Plural-Forms: nplurals=2; plural=(n != 1);\n"
HEADER
msgen -o "$WORK/body.po" "$POT"
msgcat --use-first -o "$WORK/en.po" "$WORK/header.po" "$WORK/body.po"
mkdir -p "$DEST"
msgfmt -c -o "$DEST/.tililix.mo.tmp" "$WORK/en.po"
chmod 0644 "$DEST/.tililix.mo.tmp"  # packaged: readable whatever the umask
mv -f "$DEST/.tililix.mo.tmp" "$DEST/tililix.mo"
