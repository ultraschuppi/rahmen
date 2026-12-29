# Builds the firmware on Windows and writes its two images to out\:
#   rahmen-firmware-<board>.bin        the application; a rahmen server hands it to panels over Wi-Fi
#   rahmen-firmware-<board>-full.bin   bootloader, partition table and application, for a first install
#   <board>.json                       what the web installer needs to know about the full image
#
#   .\build.ps1                build only
#   .\build.ps1 -Flash         also flash over USB
#   .\build.ps1 -Flash -Port COM5 -Board seeed_e1002
param([switch]$Flash, [string]$Port = 'COM3', [string]$Board = 'seeed_e1002')

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
. "$HOME\export-esp.ps1"
# ESP-IDF refuses long build paths on Windows.
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = 'C:\rf' }
$release = Join-Path $env:CARGO_TARGET_DIR 'xtensa-esp32s3-espidf\release'

cargo build --release --no-default-features --features $Board
if ($LASTEXITCODE) { exit $LASTEXITCODE }

New-Item -ItemType Directory -Force out | Out-Null
espflash save-image --chip esp32s3 "$release\rahmen-firmware" "out\rahmen-firmware-$Board.bin"
if ($LASTEXITCODE) { exit $LASTEXITCODE }
# The flash size goes into the image's header; 32mb is what the E1001 and the E1002 have.
espflash save-image --chip esp32s3 --merge --skip-padding --flash-size 32mb --partition-table partitions.csv --bootloader "$release\bootloader.bin" `
    "$release\rahmen-firmware" "out\rahmen-firmware-$Board-full.bin"
if ($LASTEXITCODE) { exit $LASTEXITCODE }

# What the web installer needs to know about the full image (as build.sh writes it).
$build = [regex]::Match([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("$PWD\out\rahmen-firmware-$Board.bin")), 'rahmen-fw-build:([0-9A-Za-z._-]+)').Groups[1].Value
$manifest = '{ "name": "rahmen", "version": "' + $build + '", "new_install_prompt_erase": true, "new_install_improv_wait_time": 20, "builds": [{ "chipFamily": "ESP32-S3", "parts": [{ "path": "rahmen-firmware-' + $Board + '-full.bin", "offset": 0 }] }] }'
[IO.File]::WriteAllText("$PWD\out\$Board.json", $manifest)
"built $build for $Board"

if ($Flash) {
    # `otadata` is erased so the device starts from the slot that was just written.
    espflash flash --port $Port --non-interactive --partition-table partitions.csv `
        --bootloader "$release\bootloader.bin" --erase-parts otadata "$release\rahmen-firmware"
    exit $LASTEXITCODE
}
