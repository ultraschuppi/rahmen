#!/bin/sh
# Install or update the photo frame server on Raspberry Pi OS (Debian Bookworm or newer).
#   sudo sh deploy/install.sh /mnt/disk1/photoframe
# The argument is where photos, renders and the database live: put it on the hard drive.
set -eu
DATA="${1:-}"
[ -n "$DATA" ] || { echo "usage: sudo sh deploy/install.sh /path/on/the/hard/drive/photoframe" >&2; exit 2; }
[ "$(id -u)" = 0 ] || { echo "run with sudo" >&2; exit 2; }
SRC="$(cd "$(dirname "$0")/.." && pwd)"

apt-get update
apt-get install -y python3 python3-flask python3-pil python3-waitress tzdata

id photoframe >/dev/null 2>&1 || adduser --system --group --no-create-home photoframe
mkdir -p /opt/photoframe "$DATA"
rm -rf /opt/photoframe/photoframe
cp -r "$SRC/photoframe" /opt/photoframe/
chown -R photoframe:photoframe "$DATA"

if [ ! -f /etc/default/photoframe ]; then
  cat > /etc/default/photoframe <<CONF
PHOTOFRAME_DATA=$DATA
PHOTOFRAME_PORT=8765
# Uncomment to ask for a password in the web UI (user name: anything)
#PHOTOFRAME_PASSWORD=change-me
CONF
fi

cp "$SRC/deploy/photoframe.service" /etc/systemd/system/photoframe.service
systemctl daemon-reload
systemctl enable photoframe
systemctl restart photoframe
sleep 3
systemctl --no-pager --lines=5 status photoframe || true
IP=$(hostname -I | awk '{print $1}')
echo
echo "Web UI:          http://$IP:8765/"
echo "Panel server:    http://$IP:8765        (serverUrl in the panel app's config.json)"
echo "Panel install:   http://$IP:8765/install (installUrl; put the .wgt and sssp_config.xml into $DATA/install)"
