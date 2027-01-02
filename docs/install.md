# Installing rahmen

From nothing to a frame that shows your pictures. The steps describe a Raspberry Pi; for a NAS,
Docker or another computer see [Other ways to run it](other-hosts.md).

1. [Choose: at home only, or also from outside](#1-choose-at-home-only-or-also-from-outside)
2. [Install on the Raspberry Pi](#2-install-on-the-raspberry-pi)
3. [Connect a frame](#3-connect-a-frame)
4. [Fill it](#4-fill-it)
5. [Everyday](#5-everyday)

## 1. Choose: at home only, or also from outside

rahmen works completely inside your home network: no account anywhere, nothing reachable from the
internet. You can also give the web app an **address from outside** (https, through Tailscale
Funnel). The frame and everything it shows are the same either way; the address from outside adds
this:

| | At home only | Also from outside |
|---|---|---|
| Frame, photos, information, schedule | yes | yes |
| Signing in | household password | at home the password, from outside only passkeys |
| The web app when you are away | no | yes |
| Installing the web app on a phone, **Share → rahmen** on Android (pictures, recipes) | no | yes |
| Setting up a small panel from the web app, also from an Android phone | no; use the [installer page](https://ultraschuppi.github.io/rahmen/) on a computer | yes |
| Sharing pictures from an iPhone (Shortcut) | at home | at home and away |
| Scripts and assistants with an access token | at home | from anywhere; assistants that sign in themselves (MCP with OAuth) usually need it |
| What it takes | nothing | a free Tailscale account; the web app's sign-in page is on the public internet |

**Start at home.** The address from outside can be added at any time, and nothing has to be set
up again. One reason to add it first: you want to set up a small panel with nothing but an
Android phone. How to add it: [From outside](from-outside.md).

Wherever these pages say *needs the address from outside*, they mean this table.

## 2. Install on the Raspberry Pi

In a terminal on the Pi:

```sh
curl -fsSL https://github.com/ultraschuppi/rahmen/releases/latest/download/install.sh | sudo sh
```

The script downloads the right build, checks it, sets up the service and prints the address to
open in a browser, for example `http://raspberrypi.local:8765`. The first time you open it, you
set the **household password**. It is what everyone at home signs in with.

<img src="img/first-password.png" width="300" alt="The first visit: the web app asks for a household password">

**The server's address.** A frame keeps using the address it was set up with, so that address
has to stay. A name survives a new IP address: most routers give the Pi one, such as
`raspberrypi.fritz.box` (these pages use it as the example) or `raspberrypi.lan`, and the web app
suggests the one that works on your network. If you use the IP address instead, give the Pi a
fixed one in your router.

## 3. Connect a frame

Once per frame. Each kind has its own page:

| Frame | How |
|---|---|
| Samsung EM32DX | [Samsung EM32DX](samsung-em32dx.md): a certificate from your Samsung account, then the frame installs its app from the server |
| Seeed reTerminal E1002 | [Seeed reTerminal E1002](reterminal-e1002.md): the firmware over USB from a browser, also from an Android phone |
| Seeed reTerminal E1001 | [Seeed reTerminal E1001](reterminal-e1001.md): the same way, in black and white |
| ESPHome, a Raspberry Pi with an Inky Impression, photo frame firmware | [Picture address](picture-address.md): the display fetches a finished picture |
| An old Kindle | [An old Kindle as a display](kindle.md) |

Several frames can run next to each other. Each one has its own setting for how it hangs
(**Settings › Frame**), so one can hang in portrait and another in landscape.

## 4. Fill it

All of it in the web app, from your phone:

- **Pictures:** upload several at once, or drop them on any page. After an upload rahmen suggests
  crops (faces, subject, sharpness); it does that on the Pi, without a cloud service. A photo
  taken with a tilted camera can be straightened on its page; where rahmen finds a horizon it suggests the angle.
- **Info:** the weather, calendars, rubbish collection, timetables, holidays. See
  [Information beside the picture](information.md).
- **Schedule:** when the frame wakes and gets a new picture, weekdays and weekends apart
  (**Settings › Times**). The **Schedule** tab shows the coming days: skip a picture, pin one,
  choose one yourself.
- **Small panels and picture addresses** can show pages of their own instead of the frame's
  photos: [Pages and tiles](pages.md).

<img src="img/now.png" width="250" alt="The Now tab: the picture on the frame and the one that comes next"> <img src="img/schedule.png" width="250" alt="The Schedule tab: the pictures of the next days"> <img src="img/pictures.png" width="250" alt="The Pictures tab: the library">

*Now, Schedule and Pictures in the web app. All screenshots in these guides come from a test
instance with drawn pictures and a frame that does not exist.*

## 5. Everyday

<img src="img/settings.png" width="300" alt="The Settings tab">

- **Updates:** in the web app under **Settings › Version and updates** tap **Update now**, or
  switch on **Install new versions automatically** (every night around 03:00), or run
  `sudo rahmen update` on the Pi. The database is backed up first (`/var/lib/rahmen/backup`).
  Running the install script again works too.
- **Notice early when a site changes:** rahmen reads some things from web pages (recipes, snow
  reports, the address search of a rubbish collection), and a redesign can break that. Switch on
  **Check the sources now and then** under **Settings › Version and updates**: once a week
  (daily while something is wrong) the server looks at a few fixed example pages. What can no longer be read appears there and in the
  log, with a button that opens a filled-in GitHub issue for you to send. Nothing is reported by
  itself, and the report contains nothing of your household. Off unless you switch it on.
- **Forgot the password:** `sudo rahmen set-password` on the Pi.
- **Many pictures at once** (e.g. from a USB stick):
  `sudo -u rahmen rahmen import /media/usb/Fotos` on the Pi. Folders are read with their
  subfolders, duplicates are skipped, and every picture gets crop suggestions as after an upload.
- **Where things are:** pictures and settings in `/var/lib/rahmen`, the program in `/opt/rahmen`.
  To keep the data on an attached disk, put `RAHMEN_DATA=/mnt/disk/rahmen` into
  `/etc/default/rahmen`.
- **Built yourself:** `sudo sh deploy/install.sh ./rahmen` installs your own binary.
