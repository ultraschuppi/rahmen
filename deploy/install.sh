#!/bin/sh
# Installs or updates rahmen on a Raspberry Pi (or any Linux with systemd).
#
#   curl -fsSL https://github.com/ultraschuppi/rahmen/releases/latest/download/install.sh | sudo sh
#   sudo sh install.sh ./rahmen          # a program file you built yourself
#
# The program goes to /opt/rahmen (owned by the service user, so the web app can update it),
# the data to /var/lib/rahmen unless /etc/default/rahmen sets RAHMEN_DATA (e.g. a USB disk).
set -eu
REPO=ultraschuppi/rahmen
# messages in German when the locale is German, else in English
case "${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}" in
  de*) DE=1 ;;
  *) DE= ;;
esac
say() { if [ -n "$DE" ]; then echo "$2"; else echo "$1"; fi; }
[ "$(id -u)" = 0 ] || { say "Please run with sudo." "Bitte mit sudo starten."; exit 1; }
command -v systemctl >/dev/null || { say "This system has no systemd; start rahmen by hand then." "Dieses System hat kein systemd; rahmen dann von Hand starten."; exit 1; }

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
if [ $# -ge 1 ]; then
  [ -f "$1" ] || { say "Program file $1 not found" "Programmdatei $1 nicht gefunden"; exit 1; }
  cp "$1" "$TMP/rahmen"
else
  case "$(uname -m)" in
    armv6l) ARCH=armv6 ;;
    armv7l) ARCH=armv7 ;;
    aarch64|arm64) ARCH=arm64 ;;
    x86_64|amd64) ARCH=x86_64 ;;
    *) say "There is no ready-made version for $(uname -m)." "Für $(uname -m) gibt es keine fertige Version."; exit 1 ;;
  esac
  URL="https://github.com/$REPO/releases/latest/download"
  say "Downloading rahmen for $ARCH …" "Lade rahmen für $ARCH …"
  curl -fsSL "$URL/rahmen-linux-$ARCH" -o "$TMP/rahmen-linux-$ARCH"
  curl -fsSL "$URL/SHA256SUMS" -o "$TMP/SHA256SUMS"
  (cd "$TMP" && grep " \*\{0,1\}rahmen-linux-$ARCH\$" SHA256SUMS | sha256sum -c - >/dev/null) || { say "Checksum does not match, stopping." "Prüfsumme stimmt nicht, Abbruch."; exit 1; }
  mv "$TMP/rahmen-linux-$ARCH" "$TMP/rahmen"
fi
chmod 755 "$TMP/rahmen"
"$TMP/rahmen" --version >/dev/null || { say "The program file does not run on this computer." "Die Programmdatei läuft auf diesem Rechner nicht."; exit 1; }

id rahmen >/dev/null 2>&1 || useradd --system --home-dir /var/lib/rahmen --create-home --shell /usr/sbin/nologin rahmen
if [ -f /etc/default/rahmen ]; then . /etc/default/rahmen; fi
DATA=${RAHMEN_DATA:-/var/lib/rahmen}
mkdir -p "$DATA" /opt/rahmen
chown rahmen:rahmen "$DATA" /opt/rahmen
# files made by root (an earlier "sudo rahmen update") go back to the service user
chown -R rahmen:rahmen "$DATA"
# photos, passwords and calendar links: for the service user only
chmod 750 "$DATA"
install -o rahmen -g rahmen -m 755 "$TMP/rahmen" /opt/rahmen/rahmen
# older installs had the program here; now a link, so "sudo rahmen set-password" still works
ln -sf /opt/rahmen/rahmen /usr/local/bin/rahmen

cat > /etc/systemd/system/rahmen.service <<'UNIT'
[Unit]
Description=rahmen photo frame server (Samsung EM32DX)
After=network-online.target
Wants=network-online.target

[Service]
User=rahmen
Group=rahmen
Environment=RAHMEN_DATA=/var/lib/rahmen
Environment=RAHMEN_LISTEN=0.0.0.0:8765
EnvironmentFile=-/etc/default/rahmen
ExecStart=/opt/rahmen/rahmen
# always: after an update from the web app the server exits and the new program starts
Restart=always
RestartSec=3
NoNewPrivileges=true
ProtectSystem=full
PrivateTmp=true

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable rahmen >/dev/null 2>&1
systemctl restart rahmen
sleep 2
systemctl is-active --quiet rahmen || { systemctl --no-pager --lines=10 status rahmen; exit 1; }
IP=$(hostname -I 2>/dev/null | cut -d' ' -f1)
VER=$(/opt/rahmen/rahmen --version | cut -d' ' -f2)
say "rahmen $VER is running." "rahmen $VER läuft."
say "Open in a browser: http://$(hostname).local:8765 or http://${IP:-<address>}:8765" "Im Browser öffnen: http://$(hostname).local:8765 oder http://${IP:-<adresse>}:8765"
say "Tip: give this computer a fixed IP in the router; the frame remembers the address." "Tipp: dem Rechner im Router eine feste IP geben, der Rahmen merkt sich die Adresse."
