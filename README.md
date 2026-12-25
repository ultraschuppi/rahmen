# rahmen

**An e-paper frame for the family: your photos, and the day ahead beside them.**

rahmen is a small server for your home network (a Raspberry Pi is enough) that feeds colour and
black-and-white e-paper frames. It shows your photos and, when there is something to tell, the
family's day beside them: the weather, the children's timetables from WebUntis with cancellations
and homework, the appointments from your calendars, the rubbish collection and the countdown to the
next holiday. Everything stays at home; you set it up and run it from your phone.

## Frames it runs

| Device | Panel | Support |
|---|---|---|
| Samsung EM32DX | 32″ colour (E Ink Spectra 6), 2560×1440, mains | tested daily |
| Seeed reTerminal E1002 | 7.3″ colour (Spectra 6), 800×480, battery | tested |
| Any display that loads a picture from a web address: ESPHome, a Raspberry Pi with a Pimoroni Inky Impression (7.3″ or 13.3″), photo frame firmware | 800×480 or 1600×1200, six colours or black and white | via [picture address](docs/picture-address.md) |
| An old Kindle (jailbroken; Kindle 3, 4, Touch, Basic, Paperwhite 3/4, Voyage, Oasis 1, Basic 2022/2024) with a small script | 600×800 or 1072×1448, 16 greys | via [picture address](docs/kindle.md), untested |
| 7.5″ black and white with rahmen's firmware (reTerminal E1001 and other UC8179 boards) | 800×480, battery | planned ([#31](https://github.com/ultraschuppi/rahmen/issues/31)) |

*Tested daily*: hangs at the maintainer's home. *Tested*: run by the maintainer, not every
day. *Confirmed*: reported working by others. *Via picture address*: rahmen serves a finished
picture at an address on your network; the display's own software fetches and shows it, and is
not tested by us. Another frame you would like to see, or one you can test?
[Open an issue](https://github.com/ultraschuppi/rahmen/issues).

![The frame on a school day: photo with the info column (weather, timetables, homework, calendar)](docs/frame-info-column.jpg)

*Example data, simulated in the six ink colours. On days with nothing to show, the whole photo with a
small weather box:*

![The photo with the weather box in the corner](docs/frame-weather-overlay.jpg)

## What it does

It runs on a Raspberry Pi (or any Linux box) in your home network and

- hands each frame a new picture at fixed times (weekdays and weekends apart, public holidays and
  your holidays like weekends) and tells it when to wake up next;
- converts every photo for the panel's inks (crop or whole picture, colour adjustment,
  dithering) and rotates it for frames hanging in portrait or landscape;
- comes with a web app for your phone: what is on the frame now, the programme of the next days
  (skip, pin, choose a picture yourself), occasions such as birthdays, uploading pictures (several at
  once, by drag and drop, or shared from Android), crops, schedule, orientation and battery;
- suggests crops after an upload (faces, subject, sharpness; on the Pi, no cloud service);
- shows webcams you add yourself (**Pictures › ＋ Webcam**, the address of the camera's still image):
  when there are no pictures, on holiday days, or in turn with the photos; fetched shortly before
  the frame wakes, with name and time on the picture, and replaced by a photo when it is dark or
  unreachable. Only use cameras whose operator allows it. Anyone signed in can make the server
  fetch any http(s) address this way, addresses in your home network included (on purpose: your
  own cameras);
- shows a column of information beside the picture when there is something to show (otherwise the
  whole picture, with the weather as a small box in the corner): the weather with the next hours,
  sunrise and sunset, a second place and ski resorts; your appointments from iCal calendars;
  rubbish collection; the timetables of your children from WebUntis (red: cancelled, yellow: changed);
  homework; your next holiday and the school holidays with a countdown.

Everything is one program file without dependencies. English and German: the web app follows your
browser, the picture follows the household setting.

**Your data stays at home.** Photos, school logins and calendar links live in one database file on
your server; no cloud account is needed for rahmen itself. At home you sign in with a household
password, from outside (optional, via Tailscale) only with passkeys. Internet addresses you
enter cannot lead the server into your home network, and access keys for scripts
never see calendar links or passwords.

rahmen is not the only server for e-paper frames: [Tesserae](https://github.com/dmellok/tesserae)
makes self-hosted dashboards for many more e-ink and LCD screens. rahmen is narrower: one family's
frame, with the information a household with school children needs. Its Samsung frame app comes
from [tesserae.em32dx](https://github.com/partridgeworks/tesserae.em32dx).

## What you need

- A frame from the table above.
- A computer that is on whenever the frame wakes up and sits in the same home network. A Raspberry
  Pi (any model, 32 or 64 bit) is the easy way and what the steps below describe, but it does not
  have to be one: see [Other ways to run it](#other-ways-to-run-it).
- For the Samsung frame: a computer (Windows, macOS or Linux) for its one-time setup, and a free
  Samsung account.

## 1. Install on the Raspberry Pi

In a terminal on the Pi:

```sh
curl -fsSL https://github.com/ultraschuppi/rahmen/releases/latest/download/install.sh | sudo sh
```

The script downloads the right build, checks it, sets up the service and prints the address to open
in a browser, for example `http://raspberrypi.local:8765`. The first time you open it, you set the
household password.

The frame keeps using the address you install its app from (step 2). A name such as
`raspberrypi.fritz.box` survives a new IP address; if you use the IP address instead, give the Pi a
fixed one in your router.

- **Updates:** in the web app under **Settings › Version and updates** tap **Update now**, or switch on
  **Install new versions automatically** (every night around 03:00), or run
  `sudo rahmen update` on the Pi. The database is backed up first (`/var/lib/rahmen/backup`).
  Running the install script again works too.
- **Forgot the password:** `sudo rahmen set-password` on the Pi.
- **Many pictures at once** (e.g. from a USB stick): `sudo -u rahmen rahmen import /media/usb/Fotos`
  on the Pi. Folders are read with their subfolders, duplicates are skipped, and every picture gets
  crop suggestions as after an upload.
- Pictures and settings live in `/var/lib/rahmen`, the program in `/opt/rahmen`. To keep the data on
  an attached disk, put `RAHMEN_DATA=/mnt/disk/rahmen` into `/etc/default/rahmen`.
- Built yourself: `sudo sh deploy/install.sh ./rahmen` installs your own binary.

### Other ways to run it

rahmen is a single program file without dependencies (it even brings its own certificate store).
Ready-made builds exist for Linux on x86_64, arm64, armv7 and armv6; anything else builds from
source with `cargo build --release`. What the computer has to do:

- be on at the frame's wake times (the frame fetches its picture then; in between, nothing happens);
- be in the same network as the frame, so the frame reaches it on port 8765, and keep its address
  (a name the router resolves, or a fixed IP);
- give rahmen a folder for its data (`RAHMEN_DATA`, a few hundred MB with many photos).

Ways that work:

- **Any Linux computer with systemd** (mini PC, old laptop, home server, a VM): the install script
  above works as on a Pi.
- **A NAS or a Linux computer with Docker** (Synology Container Manager, QNAP Container Station,
  TrueNAS, Unraid, …): use the image `ghcr.io/ultraschuppi/rahmen` (amd64, arm64, armv7, armv6),
  with **host networking**, the data folder on a share, and restart set to always:

  ```sh
  docker run -d --name rahmen --network host --restart unless-stopped \
    -v /volume1/docker/rahmen:/data ghcr.io/ultraschuppi/rahmen:latest
  ```

  or in a `compose.yaml`:

  ```yaml
  services:
    rahmen:
      image: ghcr.io/ultraschuppi/rahmen:latest
      network_mode: host
      restart: unless-stopped
      volumes:
        - /volume1/docker/rahmen:/data
  ```

  The container runs as user 1000: make the data folder writable for it
  (`sudo chown 1000:1000 /volume1/docker/rahmen`), or add `--user` with the folder's owner
  (`user: "1026:100"` in compose). Host networking matters: in a bridged network rahmen sees only
  the container's address, so it cannot find the frame or suggest its own address, and every
  visitor looks like one from the home network. Updates: pull the new image and recreate the
  container (`docker compose pull && docker compose up -d`); the update button in the web app says
  so instead of updating. (Docker Desktop on Windows and Mac has no real host networking; use it
  there only to try things out.)
- **A NAS without containers:** start the program file at boot with the NAS's task scheduler, e.g.
  `RAHMEN_DATA=/volume1/rahmen /volume1/rahmen/rahmen-linux-x86_64`.
- **Windows or a Mac that stays on:** works for trying it out (`rahmen.exe` built with cargo listens
  on port 8765, allow it in the firewall). For everyday use, something that does not sleep is better.

Without systemd and outside a container, **Update now** in the web app replaces the program file
and exits; whatever started rahmen (e.g. the task scheduler) has to start it again. Settings › Frame app shows
the address the frame should use; check it once after moving to another computer.

## 2. Connect a frame (once)

### Samsung EM32DX

The frame runs the app from [tesserae.em32dx](https://github.com/partridgeworks/tesserae.em32dx)
(MIT, Carl Partridge). Samsung only runs apps signed with a certificate that belongs to your frame. rahmen builds and signs
the app itself; it only needs that certificate, which you get with your Samsung account. You do not
need Tizen Studio or any developer tools.

1. On the frame, switch on **developer mode** and enter the Pi's IP address as the developer
   computer's address.
2. On a computer, open the web app, go to **Settings › Frame app**, wake the frame (short press on
   the power button) and tap **Get from the frame**: the server reads the frame's device ID (DUID).
3. Tap **Continue**. Windows: download the offered file `rahmen-samsung.cmd` and double-click it.
   macOS and Linux: paste the line shown into a terminal. Your browser opens Samsung's sign-in.
   After you sign in, the server gets the certificate from Samsung, builds the app with its own
   address and signs it (and again after every update). Samsung only accepts this sign-in on the
   computer you start it from, which is why this small helper is needed; it ends by itself.
   A certificate you already have from Tizen Studio (author.p12, distributor.p12) can be uploaded
   on the same page instead.
4. On the frame, in the e-paper app, choose **Custom** as the content source and enter the
   address the **Frame app** page suggests, e.g. `http://raspberrypi.fritz.box:8765/install`. rahmen
   suggests a name that leads to the Pi on your network; the app then uses exactly the address you
   typed. If the frame does not get through, enter the IP address the page shows instead.
5. The frame restarts, installs the app and reports. The web app shows “A frame is calling in” →
   **Connect**.
6. Under **Settings › Frame**, switch on the **test pattern** and check that the arrow on the wall
   points up. If not, change how the frame hangs (each frame has its own setting there, so one
   can hang in portrait and another in landscape).

### Seeed reTerminal E1002

rahmen can also feed a Seeed reTerminal E1002 (7.3" Spectra 6, 800×480, battery), next to the
frame or on its own. It runs rahmen's own firmware ([`firmware/`](firmware/README.md)); there
is no certificate and no app to sign.

1. Open the [installer](https://ultraschuppi.github.io/rahmen/) in Chrome or Edge on a
   computer (the web app links to it under **Settings › Frame**), plug the panel in by USB and
   press **Install**. Where you reach the web app over https, **Settings › Frame** installs
   by itself, without the detour, and connects the panel when it reports. No computer at
   hand? Chrome on an Android phone does it as well, with the panel on the phone's USB-C port.
2. The page then asks for your Wi-Fi. The panel joins it and finds the server on your network
   by itself.
3. The web app shows “A frame is calling in” → **Connect**. The panel shows a code that leads
   there.

The panel may also stand upright or upside down: say so under **Settings › Frame**. Photos get
their portrait crop, and pages of tiles are laid out for the narrow shape.

Without a computer, a panel that already has the firmware opens its own Wi-Fi `rahmen-setup`
and shows a code to scan; a page there asks for your Wi-Fi. If the panel cannot find the
server (some networks keep devices apart), enter the address on that page
(`http://raspberrypi.fritz.box:8765`). Hold a white button while pressing the green one to get
back to the setup.

A panel that lost its settings (for example after installing again with “erase”) has to be
connected again: the web app shows “A panel asks to be connected again”. If nobody reset the
panel, do not connect; something else on your network is using its name.

The panel follows the same schedule as the frame and shows the same photo, cut to its shape,
without the information column, until you give it pages of its own (next section). A server
installed from a release fetches the firmware that belongs to its version and updates its
panels over Wi-Fi when they wake.

### Any display that can fetch a picture

A display without rahmen's firmware can still show rahmen's pictures if it can load an image
from a web address: ESPHome, a Raspberry Pi with a Pimoroni Inky Impression, a photo frame
firmware with "fetch from URL". Under **Settings › Frame › Add a picture address** choose its
size and colours; it gets an address on your home network that always returns its current
picture, already dithered to its inks. It behaves like a small panel (the frame's photos or
pages of its own). It is off until you add one. Details, an ESPHome example and an Inky script:
[docs/picture-address.md](docs/picture-address.md).

### Pages of its own, tiles, scripts and assistants

A small panel can show something else than the frame. Under **Settings › Frame › Pages and
schedule** you switch it to *Its own pages*:

- A **page** is a board of up to six tiles, or a photo from the library with up to three tiles
  in a strip under it. On a board the first tile can *lead*: it gets a column of the full height
  (for a long list), with up to four tiles beside it.
- The **schedule** is a list of times, each naming a page: the work board every 30 minutes from
  08:00 to 17:00 on weekdays, a photo at 19:00. The panel sleeps in between and only redraws when
  the page has changed.
- **On mains power** (a switch on the same page, panels with rahmen's firmware): the panel looks
  every minute and shows a changed page within minutes, but at most one new picture every five
  minutes (you can go down to three on Spectra 6, as its maker recommends). A new page or a
  change you saved shows at once. If its battery runs down after all, it gets the normal times
  until it charges, and the log says so. (The E1002 does not report charging, so it is judged
  by a falling level.)
- A **tile** is a small piece of information: a number with its course, a list, a status, a
  text. States are `ok`, `warning`, `problem` and `busy` (something running); on black and white
  they are an empty, a hatched, a full and a half-filled box. The server brings three of its own from the Info tab (`rahmen.weather`, `rahmen.today`,
  `rahmen.tomorrow`); all others you fill yourself under **Info › Tiles**, or let something else
  fill them.

That something else needs an **access token** (Settings › Access › Scripts and assistants). A
token is shown once, can be revoked, and reaches as far as you say: `values` updates tiles of its
own, `tiles` also creates and deletes them, `all` reaches every tile, the pages and schedules
of the small panels, your pictures, the frame's programme and the settings. No token ever gets
a calendar link or a school login, or can change them; none installs or updates anything,
pairs a device or manages access. Below `all` a token sees only the
tiles it made itself, so not your appointments. A prefix such as `work.` keeps it to one area. Tokens also work from outside the house, so a work laptop can report in.
A token below `all` can also be allowed to **arrange one panel** (Settings › Access, under the
token): it may then set that panel's pages, schedule and mode, how it hangs and its mains-power
setting, and it may replace pages you made. Its pages can only be boards of tiles it filled
itself, so no photos and none of your appointments, and it reaches no other panel. You take
that away on its own, without revoking the token.

```sh
# from anywhere, e.g. a cron job on the work laptop
curl -X PUT http://raspberrypi.fritz.box:8765/api/tiles/work.open_prs \
  -H "Authorization: Bearer rt_…" \
  -d '{"kind": "number", "label": "Open PRs", "value": 12, "good": "down"}'
# later only the value
curl -X PUT http://raspberrypi.fritz.box:8765/api/tiles/work.open_prs -H "Authorization: Bearer rt_…" -d '{"value": 9}'
```

A list line is a text, or a record with up to three cells (a mark and a short value each), set
as columns on the right; cells that do not fit go from the right, so put the important one
first. `indent` (0–2) nests a line under the one before, `head` makes a sub-heading. A list holds
up to 16 lines and shows as many as fit. `summary` is what a tile says in a strip under a photo.

```sh
curl -X PUT http://raspberrypi.fritz.box:8765/api/tiles/work.prs -H "Authorization: Bearer rt_…" -d '{
  "kind": "list", "label": "Pull requests", "summary": "1 failing",
  "lines": [
    {"text": "#51 tiles", "cells": [{"state": "busy", "value": "3/5"}, {"state": "ok"}, {"value": "7"}]},
    {"text": "#53 docs", "indent": 1, "state": "ok", "value": "5/5"},
    {"text": "#52 power", "state": "problem", "value": "1/5"}
  ]}'
```

Everything a script can do is an **operation** with one name, reachable three ways:

| Way | How |
|-----|-----|
| HTTP | `POST /api/op/<name>` with the arguments as JSON; `GET /api/op` lists them |
| Shell | `rahmen api <name> key=value …` with `RAHMEN_URL` and `RAHMEN_TOKEN` set; `rahmen api` lists them. The releases carry the program for Windows and macOS too |
| MCP | `http://raspberrypi.fritz.box:8765/mcp` (Streamable HTTP), the operations as tools |

The operations: `tiles_kinds`, `tiles_list`, `tiles_get`, `tiles_set`, `tiles_delete`,
`tiles_restore`, `tiles_preview`, `panels_list`, `panels_get`, `panels_configure`,
`panels_preview`. The two previews answer with a picture, so an assistant can look at what it
made. With scope `all` there are also `frame_now`, `programme_get`, `programme_set`,
`pictures_list`, `pictures_update`, `pictures_delete`, `pictures_restore`, `pictures_show_next`,
`log_get`, `settings_get` and `settings_set`. Settings come without calendars' links and school
logins, and `settings_set` takes only what changes:

```sh
rahmen api settings_set settings='{"schedule": {"paused": true}}'
```

Such a token also fetches the pictures themselves (`/photos/<id>/image`) and adds one with
`POST /api/photos`; nothing else of the web app's API.

An assistant that speaks **MCP** connects in one of two ways: with a token in the
`Authorization` header, or by signing in itself. For the second it only needs the address; rahmen
then opens its sign-in in your browser and asks how far the assistant may reach (OAuth 2.1 with
PKCE; dynamic client registration and client metadata documents). What it gets is listed under
Settings › Access like any token and can be revoked there. Most applications insist on HTTPS for
this, so use the Tailscale address (below); with a pasted token plain HTTP at home is enough.

```sh
claude mcp add --transport http rahmen https://<your-pi>.<tailnet>.ts.net/mcp
```

Per token: 1200 calls an hour, 200 tiles, 16 kB per call. Deleted tiles wait 30 days in the
trash (Info › Tiles › Deleted tiles). Creating, deleting and changing a panel's pages are noted
in the log with the token's name.

## 3. Information beside the picture

On a frame hanging in landscape the information is a column beside the photo; in portrait the
same tiles go into a strip below it. All of it is optional and set up in the web app under **Info**:

- **Weather** from [Open-Meteo](https://open-meteo.com) (choose the model, e.g. DWD ICON), with
  a second place if you like.
- **Calendars**: any iCal address, e.g. the secret iCal address of a Google calendar. Multi-day
  entries (business trips, class trips) can be listed for the coming days.
- **Rubbish collection**: many councils offer an iCal subscription per address; paste it under
  Info › Calendars and waste collection and it becomes one line in the weather tile. The web app
  finds it by address for the AWB Landkreis Karlsruhe and, through the open
  [OpenERZ](https://openerz.metaodi.ch) API, for over 500 Swiss municipalities.
- **Ski resorts**: search by name (snow reports from bergfex for Austria, Germany, Switzerland,
  South Tyrol, Italy and France).
- **Holidays**: name, dates, destination and resorts; the countdown shows up beside the weather,
  the weather and snow at the destination from two weeks before, by the sea also the water
  temperature (Open-Meteo Marine). Reminders per holiday ("buy ski passes", 7 days before) appear
  in the tile from their day until departure; tick them off in the web app. A second holiday soon
  after the first shows below it with its countdown.
- **School holidays**: optionally a countdown to the next ones (Info › Vacations).
- **School (WebUntis)**: one login per child (tested with student accounts). Timetables, changes and homework. Schools decide what
  students may see; some only release the next school day. If WebUntis has an outage or turns
  connections away (see status.untis.com), the web app says so; your login is fine then, try later.
  If only the school search is down, paste the address of your school's WebUntis page
  (`https://example.webuntis.com/WebUntis/?school=example`) into the search box or "WebUntis server".

Public and school holidays come from [OpenHolidays](https://www.openholidaysapi.org) (no key, about
35 countries with their regions; Settings › Times). Without a connection, Germany falls back to its
built-in public holidays.

**Addresses at home.** rahmen fetches what you enter (calendars, webcams, the WebUntis server) so
that an internet address can never lead it into your home network, not even by a redirect. A
calendar on a NAS or a camera at home works when you enter it by its IP address or a home name
(`nas`, `nas.local`, `nas.fritz.box`); with IPv6, addresses in the server's own prefix count as
home. A home device under an internet name (`cloud.example.org`, `*.myfritz.net`, a `.ts.net`
name) is treated as on the internet and refused if it resolves into the home network.

The picture is prepared in the morning, in the afternoon (homework, tomorrow's timetable and
appointments) and in the evening from 20:00 (tomorrow), at the wake times you set.

## Signing in

The household password works at home (on the LAN). From outside, only passkeys work: under
**Settings › Access** get a one-time code at home, open the HTTPS address on the device, enter the
code and create a passkey. Purely local use without any of this always works.

## Optional: from outside and “Share → rahmen”

Without this everything works at home, just not from outside and not with Android's share menu
(Android only offers web apps as share targets over HTTPS).

Tailscale runs **only on the Pi**, with Funnel: the web app is reachable at
`https://<name>.<tailnet>.ts.net`; phones need no app and no account.

**Settings › Access** walks you through it: it asks Tailscale on the server how far things are
(installed, signed in, handing the frame on) and shows the one next command, then the passkey.
It only reads; the commands you run yourself on the server:

```sh
curl -fsSL https://tailscale.com/install.sh | sh   # once; then sign in with the link it prints
sudo tailscale up
sudo tailscale funnel --bg 8765        # survives restarts; the first time it links to the admin page to allow Funnel
sudo tailscale funnel --https=443 off  # to switch it off again
```

(On older systems such as Raspbian 9 the script gives up; take the static package from
pkgs.tailscale.com instead. On a NAS, install Tailscale from its package centre. If rahmen runs
in a container next to it, it cannot ask Tailscale and the checklist stays at the first step;
the address works all the same.)

From outside, only passkeys count, the password does not; the frame's routes (`/install`,
`/renders`, the device API) stay closed from outside.

On each phone once: at home, on a computer signed in with the password, open **Settings › Access ›
Set up a device for when away** and get a code. On the phone open the link or QR code (the
`https://…ts.net` address), enter the code, **Create passkey**. Then in Chrome: menu › **Add to
home screen › Install**. After that **rahmen** appears in the share menu of Google Photos and the
gallery; shared pictures land in the library with the passkey's name, and the app says when a
picture was there already.

**iPhone**: Safari offers no share target for web apps, so an Apple Shortcut sends the picture
instead. **Settings › Access › Share from iPhone** makes a key that can only add pictures and shows
the address to post to; the steps are in [docs/iphone-shortcut.md](docs/iphone-shortcut.md).

## Building

```sh
cargo build --release                                             # for this computer
cargo zigbuild --release --target armv7-unknown-linux-musleabihf   # for the Pi (static)
cargo test --release
TESSERAE_APP=/path/to/tesserae.em32dx/app node tests/panel_compat.js http://localhost:8765
```

`tests/panel_compat.js` runs the frame app's real logic against a running server (connect, fetch
a picture, 304 on the next wake, sleep time). Releases: a tag `vX.Y.Z` (the version in Cargo.toml)
builds all Pi variants on GitHub Actions.

## Building on it

Additions are welcome: fork the repository, build what you need and use it on your frame. When it
works well, a pull request brings it to everyone; see `CONTRIBUTING.md`. Bugs and questions go into
the issues.

## Credits and licence

rahmen is MIT licensed (see `LICENSE`). It includes:

- the frame app from [tesserae.em32dx](https://github.com/partridgeworks/tesserae.em32dx) by Carl
  Partridge (MIT), in `frame-app/`;
- Fira Sans (SIL Open Font License, `fonts/FiraSans-License.txt`);
- the SeetaFace frontal face detection model (BSD 2-Clause) via
  [rustface](https://github.com/atomashpolskiy/rustface).

---

## Deutsch: Kurzanleitung

rahmen ist ein E-Paper-Rahmen für die Familie: Fotos und daneben der Tag, also Wetter, Stundenplan
(WebUntis) mit Ausfällen und Hausaufgaben, Termine, Abfuhr, Skigebiete und der Countdown zum Urlaub.
Es läuft auf einem Raspberry Pi im Heimnetz (oder jedem anderen Rechner, der läuft, wenn der Rahmen
aufwacht, etwa einem NAS; siehe „Other ways to run it“) und versorgt den Samsung EM32DX und den
Seeed reTerminal E1002, dazu über eine Bildadresse jedes Display, das ein Bild von einer Webadresse
holen kann (ESPHome, ein Pi mit Inky Impression, ein alter Kindle mit Jailbreak, ungetestet); Schwarz-Weiß-Panels mit eigener Firmware sind
geplant. Die Daten bleiben zu Hause.
Web-App und Bild gibt es auf Deutsch; die Web-App richtet sich nach der Sprache des Browsers, das Bild
nach der Einstellung **Einstellungen › Language / Sprache**.

1. **Auf dem Pi installieren:**
   `curl -fsSL https://github.com/ultraschuppi/rahmen/releases/latest/download/install.sh | sudo sh`,
   dann die angezeigte Adresse im Browser öffnen und das Passwort festlegen.
2. **Rahmen einrichten:** am Rahmen den Entwicklermodus einschalten (IP des Pi eintragen). In der
   Web-App **Einstellungen › Rahmen-App**: Rahmen kurz wecken, **Vom Rahmen holen**, **Weiter**.
   Windows: `rahmen-samsung.cmd` laden und doppelklicken; Mac und Linux: die angezeigte Zeile im
   Terminal einfügen. Bei Samsung anmelden (kostenloses Konto); der Server holt das Zertifikat und
   baut die App selbst. Tizen Studio braucht es nicht.
3. Am Rahmen in der E-Paper-App als Inhaltsquelle **Benutzerdefiniert** wählen und die Adresse
   eintragen, die die Seite **Rahmen-App** vorschlägt, etwa `http://raspberrypi.fritz.box:8765/install`
   (ein Name übersteht eine neue IP; mit der IP dem Pi im Router eine feste geben). Der Rahmen
   installiert die App und meldet sich; in der Web-App **Verbinden** tippen.
4. Unter **Einstellungen › Rahmen** mit dem Testbild die Ausrichtung prüfen (jeder Rahmen und
   jedes kleine Panel hat dort seine eigene: quer oder hochkant).

   Auch ein Seeed reTerminal E1002 (800×480) geht als kleines Panel, neben dem Rahmen oder allein:
   den [Installer](https://ultraschuppi.github.io/rahmen/) in Chrome oder Edge öffnen (auch Chrome auf
   einem Android-Handy, das Panel dann am USB-C-Anschluss des Handys), das Panel per
   USB anstecken, **Installieren** drücken und das WLAN eingeben. Das Panel findet den Server selbst;
   in der Web-App **Verbinden** tippen. Es zeigt dieselben Bilder im selben Takt, ohne die Info-Spalte.
   Unter **Einstellungen › Rahmen › Seiten und Zeitplan** bekommt es eigene Seiten: Kacheln (Zahl,
   Liste, Status, Text) oder ein Foto, jeweils zu eigenen Zeiten. Kacheln füllt ihr unter
   **Infos › Kacheln** oder lasst sie von einem Skript oder KI-Assistenten füllen: Zugangs-Token
   unter **Einstellungen › Zugang**, dann per HTTP (`PUT /api/tiles/<name>`), `rahmen api …` oder
   MCP (`/mcp`). Näheres im englischen Abschnitt „Pages of its own, tiles, scripts and assistants“.

   Ein Display ohne unsere Firmware, das ein Bild von einer Webadresse holen kann (ESPHome, ein Pi
   mit Inky Impression, eine Bilderrahmen-Firmware), bekommt unter **Einstellungen › Rahmen ›
   Eine Bildadresse hinzufügen** eine Adresse im WLAN, die immer sein aktuelles Bild liefert. Sie ist
   aus, bis ihr eine anlegt. Siehe [docs/picture-address.md](docs/picture-address.md), für alte Kindles
   [docs/kindle.md](docs/kindle.md) (ungetestet).

5. Von unterwegs und „Teilen → rahmen“ unter Android: Tailscale Funnel auf dem Pi (siehe oben;
   **Einstellungen › Zugang** zeigt Schritt für Schritt, was noch fehlt, mit dem Befehl dazu), zu
   Hause unter **Einstellungen › Zugang** einen Code holen, am Handy damit einen Passkey anlegen und
   die Web-App installieren.
   iPhone: **Einstellungen › Zugang › Vom iPhone teilen** und ein Kurzbefehl, siehe
   [docs/iphone-shortcut.md](docs/iphone-shortcut.md).

Updates: **Einstellungen › Version und Updates** oder `sudo rahmen update`. Passwort vergessen:
`sudo rahmen set-password`. Viele Bilder auf einmal: `sudo -u rahmen rahmen import <ordner>`.

Schule (WebUntis): unter **Infos › Schule** je Kind die Schule suchen und den Zugang eintragen (getestet mit Schülerzugängen). Ist
nur die Schulsuche von Untis ausgefallen, die Adresse der WebUntis-Seite der Schule
(`https://example.webuntis.com/WebUntis/?school=example`) ins Suchfeld oder bei „WebUntis-Server“
einfügen.

Webcams: unter **Bilder › ＋ Webcam** die Adresse des Standbilds einer Kamera eintragen (nur Kameras,
deren Betreiber das erlaubt). Sie kommt dran, wenn keine Bilder da sind, an Urlaubstagen oder im
Wechsel mit den Fotos, wird kurz vor dem Aufwachen des Rahmens geholt und bei Dunkelheit oder
Ausfall durch ein Foto ersetzt. Geräte zu Hause (NAS-Kalender, Kamera) per IP-Adresse oder
Heimnamen eintragen (`nas.local`, `nas.fritz.box`): Internetnamen dürfen nicht ins Heimnetz führen.
