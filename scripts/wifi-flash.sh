#!/bin/sh
# Builds the firmware and installs it on a feeder that already runs odoshi.
# Usage: scripts/wifi-flash.sh ADDRESS [FEATURES]
set -eu
cd "$(dirname "$0")/.."
. ./.esp-env.sh
scripts/build-web.sh
cargo fw-build ${2:+--features "$2"}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
image=target/odoshi-$version.bin
espflash save-image --chip esp32s3 --flash-size 16mb \
    target/xtensa-esp32s3-none-elf/release/odoshi "$image"
curl --fail-with-body --max-time 320 -H 'Content-Type: application/octet-stream' \
    --data-binary "@$image" "http://$1/update"
echo "Installed, the feeder is restarting"
