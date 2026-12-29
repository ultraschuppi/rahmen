# Picture address

A picture address lets a display **without rahmen's firmware** show rahmen's pictures. Anything
that can load an image from a web address works: ESPHome, a Raspberry Pi with an Inky panel,
a photo frame firmware with "fetch from URL", your own script.

It is off until you add one. In the web app go to **Settings › Frame › Add a picture address**,
choose the display and a name.

<img src="img/add-picture-address.png" width="300" alt="Settings › Frame › Add a picture address: choose the display and a name">

You get an address like

    http://raspberrypi.fritz.box:8765/picture/Xy3…32 characters….png

It is **shown once**. If you lose it, press **New address** on the display's card: the old one
stops working at once. **Remove** turns the address off for good.

## What it returns

- A PNG in the display's size and native orientation, already dithered to its inks (six colours
  or black and white). A client that maps each colour to its nearest ink paints it exactly.
- Like a small panel it shows the frame's photos (without the information column), or pages of
  its own: **Pages and schedule** on its card ([Pages and tiles](pages.md)). **How it hangs** turns the picture for a display
  that stands upright.
- `ETag`: send it back as `If-None-Match` and you get `304 Not Modified` while nothing changed.
  That spares the display a refresh.
- `X-Sleep-Seconds`: when the picture changes next. Fetching every few minutes is fine too;
  answers within 30 seconds of each other come from memory, so a photo you just added can take
  up to 30 seconds to show.
- `204` while the library is empty: nothing to show yet, keep what is on the display.

It works **on the home network only**, like the frame itself: the picture shows family photos
and appointments. Keep the address like a password.

## Displays

| Display | Choose |
|---|---|
| Pimoroni Inky Impression 7.3″ (Spectra 6), Waveshare PhotoPainter, other 7.3″ Spectra 6 | 7.3″ six colours, 800 × 480 |
| 7.5″ black and white (Waveshare 7.5″ V2, TRMNL panel, reTerminal E1001 with other firmware than [ours](reterminal-e1001.md)) | 7.5″ black and white, 800 × 480 |
| Pimoroni Inky Impression 13.3″ | 13.3″ six colours, 1600 × 1200 |
| Old jailbroken Kindle (see [An old Kindle as a display](kindle.md)) | Kindle, 16 greys, 600 × 800 or 1072 × 1448 |

Other sizes: open an issue, ideally if you have the display and can test.

## Raspberry Pi with an Inky Impression

`contrib/inky/` has a small Python script and a systemd timer that fetches the picture every
five minutes and repaints only when it changed. It has not been tested on an Inky yet; reports
are welcome.

```sh
pip install inky[rpi]                  # Pimoroni's library, see github.com/pimoroni/inky
sudo mkdir -p /opt/rahmen-inky
sudo cp contrib/inky/rahmen-inky.py /opt/rahmen-inky/
sudo cp contrib/inky/rahmen-inky.service contrib/inky/rahmen-inky.timer /etc/systemd/system/
sudo systemctl edit rahmen-inky.service   # set Environment=RAHMEN_PICTURE=<your address>
sudo systemctl enable --now rahmen-inky.timer
```

rahmen itself can run on the same Pi.

## ESPHome

An example for a 7.5″ black and white Waveshare panel on an ESP32. Pins and the display model
depend on your board. This example has not been tested on a device yet.

```yaml
http_request:

online_image:
  - id: rahmen
    url: http://raspberrypi.fritz.box:8765/picture/<secret>.png
    format: PNG
    type: BINARY
    update_interval: 15min
    on_download_finished:
      - component.update: epaper

display:
  - platform: waveshare_epaper
    id: epaper
    model: 7.50inv2
    cs_pin: GPIO15
    dc_pin: GPIO27
    busy_pin: GPIO25
    reset_pin: GPIO26
    update_interval: never
    lambda: |-
      it.image(0, 0, id(rahmen));
```

For a six-colour panel use `type: RGB565` and the matching display platform. An 800 × 480
RGB565 image needs about 768 KB of memory, so the board needs PSRAM (an ESP32-S3 with PSRAM, for
example). The black-and-white `BINARY` image needs only 48 KB.
