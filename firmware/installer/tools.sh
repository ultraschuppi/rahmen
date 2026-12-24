#!/bin/sh
# Puts ESP Web Tools, the part of the installer page that flashes and talks to the panel,
# next to the page:
#
#   firmware/installer/tools.sh <folder of the site>
#
# The page gets it from its own site, in exactly this version and checked against this
# checksum, because the Wi-Fi password is typed into it. To move to a newer version, change
# both lines (npm view esp-web-tools dist.integrity) and try the installer with a panel.
set -eu
version=10.5.2
sha512=i5qsHv1bnrb/9gmKEN7qIaDTMOMy6OctrgFVXStrU2s79erY2Z7IKydveNk0eDhQTarfwyR4eXspOUIF6kYawg==

site=$1
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/tools.tgz" "https://registry.npmjs.org/esp-web-tools/-/esp-web-tools-$version.tgz"
got=$(openssl dgst -sha512 -binary "$tmp/tools.tgz" | openssl base64 -A)
if [ "$got" != "$sha512" ]; then
    echo "esp-web-tools $version: checksum does not match" >&2
    exit 1
fi
tar -xzf "$tmp/tools.tgz" -C "$tmp" package/dist/web
rm -rf "$site/esp-web-tools"
mkdir -p "$site"
mv "$tmp/package/dist/web" "$site/esp-web-tools"
