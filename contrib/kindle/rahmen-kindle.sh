#!/bin/sh
# Shows a rahmen picture address on a jailbroken Kindle (docs/kindle.md).
# Untested on hardware: please report how it goes (an issue is welcome).
#
# Fetches the picture, repaints only when it changed (200; 304 and 204 leave the screen alone)
# and waits as long as X-Sleep-Seconds says. Draws with FBInk if present, else with eips.
# A transfer that breaks off is never shown: the picture is only taken when the download
# finished and the status was 200.

RAHMEN_PICTURE="${RAHMEN_PICTURE:-http://raspberrypi.fritz.box:8765/picture/SECRET.png}"
DIR="${RAHMEN_DIR:-/mnt/us/rahmen}"
mkdir -p "$DIR"
IMG="$DIR/picture.png"
NEW="$DIR/new.png"
HDR="$DIR/headers"
TAG="$DIR/etag"

show() {
    if command -v fbink >/dev/null 2>&1; then
        fbink -q -c -f -g file="$1"
    else
        eips -c
        eips -f -g "$1"
    fi
}

# What this wget understands: old busybox builds may lack -S (headers) and -T (timeout).
WGET_OPTS=""
if ! command -v curl >/dev/null 2>&1; then
    help=$(wget --help 2>&1)
    case "$help" in *"-T "*) WGET_OPTS="$WGET_OPTS -T 60" ;; esac
    case "$help" in *"-S"*) WGET_OPTS="$WGET_OPTS -S" ;; esac
fi

# fetch: prints the HTTP status, 000 when the transfer failed; the body is in $NEW, the
# headers in $HDR
fetch() {
    rm -f "$NEW" "$HDR"
    if command -v curl >/dev/null 2>&1; then
        if [ -s "$TAG" ]; then
            code=$(curl -s -m 60 -o "$NEW" -D "$HDR" -w '%{http_code}' -H "If-None-Match: $(cat "$TAG")" "$RAHMEN_PICTURE")
        else
            code=$(curl -s -m 60 -o "$NEW" -D "$HDR" -w '%{http_code}' "$RAHMEN_PICTURE")
        fi
        rc=$?
        # curl prints 200 even when the body broke off after the headers
        [ "$rc" -eq 0 ] && echo "$code" || echo 000
    else
        # busybox wget: no ETag, the file is compared instead; -S writes the headers to stderr
        # shellcheck disable=SC2086
        wget -q $WGET_OPTS -O "$NEW" "$RAHMEN_PICTURE" 2>"$HDR"
        rc=$?
        if [ "$rc" -ne 0 ]; then
            echo 000
        elif [ ! -s "$NEW" ]; then
            echo 204
        elif [ -s "$IMG" ] && cmp -s "$NEW" "$IMG"; then
            echo 304
        else
            echo 200
        fi
    fi
}

while true; do
    code=$(fetch)
    if [ "$code" = "200" ] && [ -s "$NEW" ]; then
        mv "$NEW" "$IMG"
        sed -n 's/^ *[Ee][Tt][Aa][Gg]: *//p' "$HDR" | tr -d '\r' > "$TAG"
        show "$IMG"
    else
        # nothing new, nothing yet, or a broken transfer: keep the screen and the old ETag
        rm -f "$NEW"
    fi
    wait=$(sed -n 's/^ *[Xx]-[Ss]leep-[Ss]econds: *\([0-9]*\).*/\1/p' "$HDR" 2>/dev/null | head -n 1)
    [ -n "$wait" ] || wait=300
    [ "$wait" -lt 60 ] && wait=60
    [ "$wait" -gt 3600 ] && wait=3600
    sleep "$wait"
done
