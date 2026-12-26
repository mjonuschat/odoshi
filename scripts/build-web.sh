#!/bin/sh
# Builds the web pages into the file that the firmware contains. Needs bun.
set -eu
cd "$(dirname "$0")/../web"
bun install --frozen-lockfile
bun run lint
bun test
bun run build
gzip -9nc dist/index.html > ../src/pages/app.html.gz
ls -l ../src/pages/app.html.gz
