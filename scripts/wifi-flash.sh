#!/bin/sh
# Builds a test build and sends it to a feeder that already runs one.
# Usage: scripts/wifi-flash.sh ADDRESS [MORE_FEATURES]
set -eu
cd "$(dirname "$0")/.."
. ./.esp-env.sh
cargo fw-build --features "remote-flash${2:+,$2}"
image=$(mktemp)
trap 'rm -f "$image"' EXIT
espflash save-image --chip esp32s3 --flash-size 16mb \
    target/xtensa-esp32s3-none-elf/release/odoshi "$image"
python3 - "$1" "$image" <<'EOF'
import socket, struct, sys

data = open(sys.argv[2], "rb").read()
with socket.create_connection((sys.argv[1], 3232), timeout=60) as feeder:
    feeder.sendall(struct.pack("<I", len(data)) + data)
    answer = feeder.recv(100).decode().strip()
print(answer)
sys.exit(not answer.startswith("ok"))
EOF
