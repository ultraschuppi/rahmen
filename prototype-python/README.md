# Photo frame server for the Samsung EM32DX

Shows a rotating mix of your photos on a Samsung EM32DX 32" colour e-paper panel (E Ink Spectra 6), and changes the photo at set times of day, for example 07:00 and 12:00. It runs on a Raspberry Pi (a Pi 2 is enough) and has a web interface for your phone or computer:

- **Now:** what's on the panel, what comes next (with a button to pick another), the next few days, the panel's battery and last check-in.
- **Photos:** take photos out of the rotation or put them back, mark favourites, delete. Each photo's page has a preview of how it will look in the six inks, the crop centre (tap the important part) and "show it at …".
- **Add:** upload from the phone (on Android the picker includes Google Photos), drop files into an inbox folder, or pick from Google Photos.
- **Settings:** the times, time zone, pause, how the panel hangs, colour and tone with a live preview, and the mix rules.

## How it works

```
Pi (this server)                                          Panel (EM32DX)
 ├─ photo library on the hard drive                        sleeps with Wi-Fi off
 ├─ chooses the photo for each time slot ahead of time     │  wakes itself at 07:00 / 12:00
 ├─ renders it before the panel wakes: crop/fit, tone,     ▼
 │   dither to the 6 inks, rotate to 2560×1440        ◄── check-in: frame? status?
 └─ tells the panel when to wake next (wake_at)       ──► PNG, server time, next wake
                                                           paints, sets its alarm, sleeps
```

The panel runs the **tesserae.em32dx** Tizen app by Carl Partridge
(<https://github.com/partridgeworks/tesserae.em32dx>, MIT). That app handles the hard parts on
the panel: waking itself from deep sleep, correcting its fast clock, and its settle and sleep
timings. This server speaks the small part of the Tesserae device API that the app uses, so the
app works unchanged. Its `docs/TECH-DETAILS.md` is the best reference for how the panel behaves.

**Battery:** each wake costs about 1–1.25 % no matter what is shown (measured by tesserae.em32dx),
so it is the number of times a day, not the photos, that sets battery life. Two a day is about
4–7 weeks per charge. The dashboard shows the battery trend.

## 1. Install on the Raspberry Pi

Needs Raspberry Pi OS (Bookworm or newer; the 32-bit Lite version is fine on a Pi 2) and the
hard drive mounted at a fixed path. Use `/etc/fstab` with the drive's UUID, so it is there after
a reboot.

```sh
git clone <this repo> photoframe && cd photoframe   # or copy the folder over
sudo sh deploy/install.sh /mnt/disk1/photoframe     # data folder on the hard drive
```

The script installs the Debian packages (`python3-flask`, `python3-pil`, `python3-waitress`, so
nothing is compiled on the Pi), creates a `photoframe` system user and a systemd service, and
prints the addresses. Then open `http://<pi>:8765/`.

- **A fixed address:** give the Pi a DHCP reservation in the router, because the panel app has
  the address built in.
- **A password:** set `PHOTOFRAME_PASSWORD` in `/etc/default/photoframe`, then run
  `sudo systemctl restart photoframe`. The panel's own API is protected by its device token, not
  by this password.
- **Updates:** `git pull && sudo sh deploy/install.sh /mnt/disk1/photoframe`. Your settings and
  photos stay as they are.
- **Logs:** use the Log page, or `journalctl -u photoframe -f`.

What goes in the data folder:

| Path | What it is |
|---|---|
| `originals/` | your photos, named by content hash (duplicates are skipped) |
| `inbox/` | drop photos here (e.g. a Samba share or Syncthing folder): they are **moved** into the library every 10 min |
| `renders/`, `thumbs/` | generated, safe to delete |
| `install/` | the panel app (`.wgt` + `sssp_config.xml`) for the panel's Custom content source |
| `photoframe.db` | catalogue, schedule, settings, panel log (SQLite) |

Back up `originals/` and `photoframe.db`.

## 2. Put the app on the panel

Follow the tesserae.em32dx README, steps 1–9. In short: a free Samsung account, Tizen Studio
with the TV extensions, Developer Mode on the panel, a Partner certificate for the panel's DUID,
then build and sign the app. In step 7, set the app's `config.json` to this server:

```json
{ "fwVersion": "0.1.7", "serverUrl": "http://192.168.1.20:8765", "installUrl": "http://192.168.1.20:8765/install" }
```

Copy the `dist/*.wgt` and `dist/sssp_config.xml` that `tools/package.sh` produces into
`<data>/install/`. In the Samsung E-Paper phone app, set **Content source → Custom** to
`http://<pi>:8765/install` and set the panel's orientation to **Landscape**, even if it hangs
upright. Keep the panel on USB-C power while you set it up.

On its first wake the app shows "Register me in Tesserae". **Approve** it on the dashboard of the
web UI; it pairs within 30 seconds. The app's alternative, a 6-digit code, works too: make one on
the dashboard.

Then set **Settings → Display → How the panel hangs** and switch on **test arrow**. Press the
panel's power button: the arrow must point up. If it doesn't, pick the other mount and press
again. Switch the test arrow off when it is right.

**Never change the install URL later:** a new URL is a fresh install, which wipes the app's
pairing, and you would have to approve the panel again.

## 3. Google Photos setup (optional)

Since March 2025 Google lets an app see only the photos you pick in Google's own picker (the
Picker API). There is no automatic "whole library" access any more. This needs a free Google
Cloud OAuth client, made once:

1. Go to <https://console.cloud.google.com/>, create a project and enable the **Google Photos Picker API**.
2. Set up the **OAuth consent screen**: External, add yourself as a test user.
3. Under **Credentials → Create credentials → OAuth client ID**, choose either:
   - **TVs and Limited Input devices**: you sign in by typing a code at google.com/device. This
     is the nicest way, *if* Google allows the Picker scope for this client type (not confirmed);
   - **Desktop app**: you sign in, the browser ends on a `http://localhost/?code=…` page that
     doesn't load, and you paste that address into the web UI. This works anywhere.
4. Enter the client ID and secret under **Settings → Google Photos**. Then on **Add**: connect,
   **Pick photos**, choose photos or albums in Google Photos, and tap Done. The server downloads
   them straight away, because Google's download links expire after about an hour.

While the consent screen is in **Testing** mode, Google ends the sign-in after 7 days. That is
fine here, because you only need it while picking. Connect again the next time you add photos.

## Tuning the look

Spectra 6 inks are dark and muted next to a phone screen, so photos need more saturation and
contrast than you would expect. The renderer:

1. dithers (Floyd–Steinberg) towards the **measured** colours of the inks;
2. sends the panel the six **pure** colours;
3. previews in the measured colours.

The measured colours are community values for Spectra 6 panels. For a better match, photograph
the test arrow's colour bars on your own panel in daylight, then adjust the six colour pickers
under **Settings → Colour and tone**.

Landscape photos on an upright panel lose a lot when cropped. **Automatic** fitting crops when at
most 35 % of the photo is lost, and otherwise shows the whole photo with a border. You can choose
per photo, and tap the photo to move the crop centre.

## Development

```sh
python3 -m venv .venv && .venv/bin/pip install flask waitress pillow pytest
.venv/bin/python -m photoframe --data ./data         # http://localhost:8765
.venv/bin/python -m pytest tests
# the real panel app logic against a running server (needs a tesserae.em32dx checkout):
TESSERAE_APP=../tesserae.em32dx/app node tests/panel_compat.js http://localhost:8765
```

The tesserae.em32dx app can also run in desktop Chrome against this server (see its
"Development" section): the device API sends the CORS headers it needs.

## Device API (what the panel app calls)

| Call | Answer |
|---|---|
| `POST /api/v1/device/discover` | `registered:false` until approved in the web UI, then the device token |
| `POST /api/v1/device/register` | pair with the 6-digit code (also the app's "is this kind known?" probe) |
| `GET /api/v1/device/<id>/frame` | `{url, render_id, …}` + `ETag`, `304` if unchanged, `204` with no photos |
| `POST /api/v1/device/<id>/status` | stores battery/Wi-Fi; returns `server_time`, `wake_at` (next slot), `next_poll_s` |
| `POST /api/v1/device/<id>/log` | the app's log lines, on the Log page |
| `GET /renders/<key>.png` | the frame: indexed PNG, 2560×1440, 6 colours, with `Content-Length` |
| `GET /install/<file>` | the app package for the panel's launcher, with `Content-Length` |

A panel that checks in up to `early_minutes` (default 20) before a slot already gets that slot's
photo, because it wakes a little early on purpose and its clock drifts.
