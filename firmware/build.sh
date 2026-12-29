#!/bin/sh
# Builds the firmware for one board and writes to out/:
#   rahmen-firmware-<board>.bin        the application; a rahmen server hands it to panels over Wi-Fi
#   rahmen-firmware-<board>-full.bin   bootloader, partition table and application, for a first install
#   <board>.json                       what the web installer needs to know about the full image
# Needs the ESP Rust toolchain (espup) and espflash. On Windows use build.ps1.
#
#   ./build.sh [board]        seeed_e1001 or seeed_e1002 (the default)
set -eu
cd "$(dirname "$0")"
board=${1:-seeed_e1002}
release=${CARGO_TARGET_DIR:-target}/xtensa-esp32s3-espidf/release

# every build of one commit carries the same number
RAHMEN_FW_STAMP=${RAHMEN_FW_STAMP:-$(git log -1 --format=%ct 2>/dev/null || true)}
export RAHMEN_FW_STAMP

cargo build --release --no-default-features --features "$board"

mkdir -p out
espflash save-image --chip esp32s3 "$release/rahmen-firmware" "out/rahmen-firmware-$board.bin"
# The flash size goes into the image's header; 32mb is what the E1001 and the E1002 have.
espflash save-image --chip esp32s3 --merge --skip-padding --flash-size 32mb --partition-table partitions.csv \
    --bootloader "$release/bootloader.bin" "$release/rahmen-firmware" "out/rahmen-firmware-$board-full.bin"

# the build's name, as the firmware itself carries it
build=$(grep -a -o 'rahmen-fw-build:[0-9A-Za-z._-]*' "out/rahmen-firmware-$board.bin" | head -n 1 | cut -d: -f2)
cat > "out/$board.json" <<EOF
{
  "name": "rahmen",
  "version": "$build",
  "new_install_prompt_erase": true,
  "new_install_improv_wait_time": 20,
  "builds": [{ "chipFamily": "ESP32-S3", "parts": [{ "path": "rahmen-firmware-$board-full.bin", "offset": 0 }] }]
}
EOF
echo "built $build for $board"
