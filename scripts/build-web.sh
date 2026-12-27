#!/bin/sh
# Builds the two files that the firmware contains: the web page and the license notices. Run it
# before any cargo command that compiles the library. Needs bun and cargo-about.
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
bun notices.ts
ls -l ../src/pages/app.html.gz ../src/pages/notices.txt.gz
