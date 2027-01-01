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
| [Samsung EM32DX](docs/samsung-em32dx.md) | 32″ colour (E Ink Spectra 6), 2560×1440, mains | tested daily |
| [Seeed reTerminal E1002](docs/reterminal-e1002.md) | 7.3″ colour (Spectra 6), 800×480, battery | tested daiy |
| [Seeed reTerminal E1001](docs/reterminal-e1001.md) | 7.5″ black and white, 800×480, battery | tested daily |
| Any display that loads a picture from a web address: ESPHome, a Raspberry Pi with a Pimoroni Inky Impression (7.3″ or 13.3″), photo frame firmware | 800×480 or 1600×1200, six colours or black and white | via [picture address](docs/picture-address.md) |
| An old Kindle (jailbroken; Kindle 3, 4, Touch, Basic, Paperwhite 3/4, Voyage, Oasis 1, Basic 2022/2024) with a small script | 600×800 or 1072×1448, 16 greys | via [picture address](docs/kindle.md), untested |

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

rahmen runs on a Raspberry Pi (or a NAS, or any Linux box) in your home network and

- hands each frame a new picture at fixed times (weekdays and weekends apart, public holidays and
  your holidays like weekends) and tells it when to wake up next;
- converts every photo for the panel's inks (crop or whole picture, colour adjustment,
  dithering) and turns it for frames hanging in portrait or landscape;
- shows a column of information beside the picture when there is something to show: the weather
  with the next hours, your appointments from iCal calendars, the rubbish collection, your
  children's timetables from WebUntis (red: cancelled, yellow: changed), homework, your next
  holiday and the school holidays with a countdown. On other days the whole picture, with the
  weather as a small box in the corner. See [Information beside the picture](docs/information.md);
- comes with a web app for your phone: what is on the frame now, the programme of the next days
  (skip, pin, choose a picture yourself), occasions such as birthdays, uploading pictures (several
  at once, by drag and drop, or shared from the phone), crops, schedule and battery;
- suggests crops after an upload (faces, subject, sharpness; on the Pi, no cloud service);
- shows webcams you add yourself, for example the view at your holiday destination;
- lets a small panel show pages of its own: boards of tiles (a number, a list, a status, a
  text) that you, a script or an AI assistant fill. See [Pages and tiles](docs/pages.md);
- puts a recipe on the display while you cook, fetched from a link you paste or share from your
  phone (Chefkoch and three more German sites). See [Recipes](docs/recipes.md).

<img src="docs/img/now.png" width="250" alt="The web app on a phone: what is on the frame now"> <img src="docs/img/schedule.png" width="250" alt="The web app: the pictures of the next days"> <img src="docs/img/pictures.png" width="250" alt="The web app: the picture library">

*The web app, with drawn example pictures.*

Everything is one program file without dependencies. The web app and the picture are in English
and German: the web app follows your browser, the picture follows the household setting
(**Settings › Language**).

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
  Pi (any model, 32 or 64 bit) is the easy way; a NAS, Docker or another Linux computer work too
  ([Other ways to run it](docs/other-hosts.md)).
- For the Samsung frame: a computer (Windows, macOS or Linux) for its one-time setup, and a free
  Samsung account.

## Getting started

In a terminal on the Pi:

```sh
curl -fsSL https://github.com/ultraschuppi/rahmen/releases/latest/download/install.sh | sudo sh
```

Open the address it prints, set the household password, connect your frame and upload pictures.
The guide takes you through it step by step: **[Installing rahmen](docs/install.md)**.

rahmen works completely at home. An address from outside is optional and can be added later; it
brings the web app to your phone when you are away, sharing from Android, and setting up a small
panel with nothing but an Android phone. What it adds and what it takes:
[At home only, or also from outside](docs/install.md#1-choose-at-home-only-or-also-from-outside).

## The guides

| | |
|---|---|
| [Installing rahmen](docs/install.md) | from nothing to a frame that shows your pictures; updates, password, importing many pictures |
| [Other ways to run it](docs/other-hosts.md) | Docker, a NAS, another Linux computer |
| [Samsung EM32DX](docs/samsung-em32dx.md) | the certificate and the frame app |
| [Seeed reTerminal E1002](docs/reterminal-e1002.md) | the firmware over USB, from a computer or an Android phone |
| [Seeed reTerminal E1001](docs/reterminal-e1001.md) | the same for the black and white one |
| [Picture address](docs/picture-address.md) | ESPHome, a Raspberry Pi with an Inky Impression, other displays that fetch a picture |
| [An old Kindle as a display](docs/kindle.md) | a jailbroken Kindle with a small script |
| [Information beside the picture](docs/information.md) | weather, calendars, rubbish collection, WebUntis, holidays, webcams |
| [Pages and tiles](docs/pages.md) | what a small panel shows instead of the frame's photos |
| [Recipes on the display](docs/recipes.md) | a recipe in place of the picture while you cook |
| [Tiles from scripts and assistants](docs/tiles-and-scripts.md) | access tokens, the HTTP interface, `rahmen api`, MCP |
| [Coding agents on e-paper](docs/coding-agents.md) | which agent waits for you, worktrees and pull requests from remora |
| [From outside](docs/from-outside.md) | Tailscale Funnel, passkeys, the web app as an app, sharing from Android |
| [Sharing pictures from an iPhone](docs/iphone-shortcut.md) | an Apple Shortcut |

## Building on it

Additions are welcome: fork the repository, build what you need and use it on your frame. When it
works well, a pull request brings it to everyone; building, testing and how contributions work
are in [CONTRIBUTING.md](CONTRIBUTING.md). Bugs and questions go into the
[issues](https://github.com/ultraschuppi/rahmen/issues).

## Credits and licence

rahmen is MIT licensed (see `LICENSE`). It includes:

- the frame app from [tesserae.em32dx](https://github.com/partridgeworks/tesserae.em32dx) by Carl
  Partridge (MIT), in `frame-app/`;
- Fira Sans (SIL Open Font License, `fonts/FiraSans-License.txt`);
- the SeetaFace frontal face detection model (BSD 2-Clause) via
  [rustface](https://github.com/atomashpolskiy/rustface).
