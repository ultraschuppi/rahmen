#!/usr/bin/env python3
"""Shows a rahmen picture address on a Pimoroni Inky Impression (docs/picture-address.md).

Run it every few minutes (see rahmen-inky.timer). It repaints only when the picture changed:
the server answers 304 to the ETag of the last one, and the panel is left alone.

    RAHMEN_PICTURE=http://raspberrypi.fritz.box:8765/picture/<secret>.png python3 rahmen-inky.py

Needs Pimoroni's library: `pip install inky[rpi]` (see github.com/pimoroni/inky).
Not yet tested on an Inky: please report how it goes (an issue is welcome).
"""
import io
import os
import sys
import urllib.error
import urllib.request

from PIL import Image

STATE = os.path.expanduser("~/.cache/rahmen-inky.etag")


def fetch(url):
    """The new picture as bytes and its ETag, or None when there is nothing new."""
    req = urllib.request.Request(url, headers={"User-Agent": "rahmen-inky"})
    try:
        with open(STATE) as f:
            req.add_header("If-None-Match", f.read().strip())
    except FileNotFoundError:
        pass
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            if r.status == 204:
                return None
            return r.read(), r.headers.get("ETag", "")
    except urllib.error.HTTPError as e:
        if e.code == 304:
            return None
        raise


def main():
    url = os.environ.get("RAHMEN_PICTURE") or (sys.argv[1] if len(sys.argv) > 1 else "")
    if not url:
        sys.exit("Set RAHMEN_PICTURE to the picture address from the web app.")
    got = fetch(url)
    if got is None:
        return
    data, etag = got
    from inky.auto import auto

    display = auto()
    img = Image.open(io.BytesIO(data)).convert("RGB")
    if img.size != tuple(display.resolution):
        sys.exit(f"The picture is {img.size[0]}×{img.size[1]}, the panel {display.resolution[0]}×{display.resolution[1]}: choose the matching display when adding the address.")
    # Already dithered to the panel's six pure inks. With saturation 1.0 the library's palette is
    # the pure one, so each colour lands on its own ink and nothing is dithered a second time
    # (the default 0.5 mixes towards duller colours and dithers again). Untested on hardware.
    try:
        display.set_image(img, saturation=1.0)
    except TypeError:
        # a panel whose set_image takes no saturation (older or black-and-white Inky)
        display.set_image(img)
    display.show()
    os.makedirs(os.path.dirname(STATE), exist_ok=True)
    with open(STATE, "w") as f:
        f.write(etag)


if __name__ == "__main__":
    main()
