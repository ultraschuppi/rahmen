#!/bin/sh
# Installs or updates rahmen on a Raspberry Pi (or any Linux with systemd).
#   sudo sh install.sh ./rahmen            # binary next to this script
# Data goes to /var/lib/rahmen unless /etc/default/rahmen sets RAHMEN_DATA (e.g. a USB disk).
set -eu
BIN=${1:-./rahmen}
[ "$(id -u)" = 0 ] || { echo "bitte mit sudo starten"; exit 1; }
[ -f "$BIN" ] || { echo "Programmdatei $BIN nicht gefunden"; exit 1; }
id rahmen >/dev/null 2>&1 || useradd --system --home-dir /var/lib/rahmen --create-home --shell /usr/sbin/nologin rahmen
install -m 755 "$BIN" /usr/local/bin/rahmen
DIR=$(dirname "$0")
install -m 644 "$DIR/rahmen.service" /etc/systemd/system/rahmen.service
if [ -f /etc/default/rahmen ]; then . /etc/default/rahmen; fi
mkdir -p "${RAHMEN_DATA:-/var/lib/rahmen}" && chown rahmen:rahmen "${RAHMEN_DATA:-/var/lib/rahmen}"
systemctl daemon-reload
systemctl enable rahmen >/dev/null
systemctl restart rahmen
sleep 1
systemctl --no-pager --lines=3 status rahmen || true
IP=$(hostname -I 2>/dev/null | cut -d' ' -f1)
echo "Fertig. Im Browser öffnen: http://$(hostname).local:8765 oder http://${IP:-<pi-adresse>}:8765"
