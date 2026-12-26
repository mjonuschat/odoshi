#!/bin/sh
# Builds the web pages into the file that the firmware contains. Needs bun.
set -eu
cd "$(dirname "$0")/../web"
bun install --frozen-lockfile
bun run lint
bun test
bun run build
# Wi-Fi setup has no internet, so everything must be in the one file.
if [ "$(find dist -type f | wc -l)" -ne 1 ] ||
    grep -qE '(src|href)="(https?:)?//|url\(["'"'"']?(https?:)?//|@import' dist/index.html; then
    echo "The page needs something outside its own file" >&2
    exit 1
fi
gzip -9nc dist/index.html > ../src/pages/app.html.gz
ls -l ../src/pages/app.html.gz
