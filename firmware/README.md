# Firmware for small panels

What runs on a small e-paper panel that shows what a rahmen server sends. Two boards
are supported, the same ESP32-S3 with a battery behind different displays:

- **Seeed reTerminal E1002** (`seeed_e1002`): 7.3" Spectra 6, 800×480.
- **Seeed reTerminal E1001** (`seeed_e1001`): 7.5" black and white, 800×480. Its driver follows
  GxEPD2's and Seeed's examples.
  Run on one device in black and white; its four greys for photos have not been on a device yet.

The device stays simple: it wakes, asks the server for its picture, paints it if it changed, and
sleeps for as long as the server said. Everything that decides what is shown lives on the server.

Most people never build this: a rahmen server's web app (opened over https) or the
[web installer](https://ultraschuppi.github.io/rahmen/) puts a released firmware on a panel, and
the server keeps its panels up to date over Wi-Fi.

## How a panel gets going

1. **Firmware.** The server's web app (Settings › Frame, where it is open over https or on
   `localhost`) or the web installer flashes it over USB (Chrome or Edge on a computer, or
   Chrome on an Android phone with the panel on its USB-C port).
2. **Wi-Fi.** Right after flashing, the installer page asks for the Wi-Fi and sends it over the
   cable ([Improv](https://www.improv-wifi.com/serial/), `src/improv.rs`). Without a computer:
   a panel that has no Wi-Fi to join opens its own, `rahmen-setup`, and shows its password and a
   code to scan; a page opens there that asks for the Wi-Fi (`src/setup.rs`).
3. **Server.** The panel shouts `rahmen?` into the network and takes the server that answers
   (`src/find.rs`, the server's `src/discover.rs`). An address can be typed on the setup page
   instead, for networks where that does not get through. If the server later stops answering
   at its address, the panel looks for it again.
4. **Connect.** The panel announces itself and shows a code that leads to the server's web app,
   where somebody presses *Connect* (Settings › Frame). The next new panel to report within
   15 minutes of pressing Install in the web app is connected without that. From then on it has
   a token of its own.

## How panel and server talk

```
POST /api/v1/device/discover
{"device_id": "e1002_<last six digits of the MAC>", "mac": "…", "kind": "seeed_e1002", "name": "…", "fw_version": "<build>"}
```

Answers `{"registered": true, "device_token": "…"}` once somebody connected the panel. Until
then the panel asks again every minute (after half an hour: every half hour).

```
GET /api/v1/device/<device_id>/frame?battery_mv=<mV>&fw=<build>[&bits=<bits>]
Authorization: Bearer <device_token>
If-None-Match: "<fingerprint of the picture the panel shows>"
```

- `200`: the body is the raw frame, rows top to bottom, the leftmost pixel in a byte's highest
  bits, values are the panel's ink codes. `ETag` is its fingerprint.
  - E1002: 192 000 bytes, 4 bits per pixel (0 black, 1 white, 2 yellow, 3 red, 5 blue, 6 green).
  - E1001: 48 000 bytes, 1 bit per pixel (0 black, 1 white). Firmware that says `bits=2` gets
    photos as 96 000 bytes, 2 bits per pixel (0 black, 1 dark grey, 2 light grey, 3 white), with
    the header `X-Bits: 2`. Without that header the frame is in the plain format, as pages of
    tiles always are. Older firmware says nothing and never gets greys.
- `304`: the panel already shows this picture and must not refresh (a refresh flickers, on Spectra 6 for 20–30 s).
- `204`: the server has no picture yet. `401`: the server does not know the token (any more);
  the panel forgets it and announces itself again.
- `X-Sleep-Seconds`: how long to sleep before asking again.
- `X-Firmware: <build>`: the server holds a newer firmware. The panel fetches it from
  `GET /api/v1/device/<device_id>/firmware` into its other firmware slot and restarts into it.
  A firmware that does not reach the server after its first start is rolled back by the
  bootloader and not tried again; a download that fails is tried three times. The file the
  server offers is the application image (`rahmen-firmware-<board>.bin`), not the `-full.bin`.

### What this trusts

The panel trusts the home network, as the frame does:

- Firmware over Wi-Fi is not signed and comes over plain HTTP, like the pictures. The server
  itself only takes images whose checksum its release lists.
- A panel without a token (new, erased, or after its server answered that it does not know
  the token any more) takes whoever answers its `rahmen?` first. A device on the same network could pose as the server at that moment, show its own
  pictures and offer its own firmware (which could read the stored Wi-Fi password).
- A panel that is connected only follows its own server. When the server stops answering at
  its address, the panel asks `rahmen? <device id> <random number>` and takes an answer only
  with proof: `rahmen <port> <version> <proof>`, an HMAC-SHA256 with the panel's token as key
  over `rahmen-discover\n<number>\n<ip>:<port>`, the address being the one the answer comes
  from. For that the server hands a small panel its token only once per connecting. A panel
  that lost it (settings erased) asks again and has to be connected again in the web app.
  Running the setup again keeps the token only if that server then proves to be on the
  Wi-Fi (and is the one entered, if an address was entered); otherwise the panel drops the
  token without sending it anywhere and asks to be connected like a new one.
- Panel and server talk in plain HTTP. Somebody who can redirect traffic on the home network
  can still read pictures and the token on the way.

The panel's own texts (setup page, hints on the screen) are English only so far: it has no
language setting before it knows a server.

## Build

Needs the ESP Rust toolchain ([espup](https://github.com/esp-rs/espup)) and
[espflash](https://github.com/esp-rs/espflash).

```sh
./build.sh seeed_e1002              # or seeed_e1001; Linux, macOS; writes out/
```
```powershell
.\build.ps1 -Board seeed_e1002      # Windows; -Flash also flashes over USB (-Port COM5)
```

`out/rahmen-firmware-<board>.bin` is the application. Copy it to `firmware/<board>.bin` in a
server's data folder and that server offers it to its panels. `…-full.bin` contains bootloader
and partition table as well, for a first install (`espflash write-bin 0x0 …` or the web installer).

Every build has a name such as `0.6.1-b1766500000`: rahmen's version and a build number. A
server offers its image only to panels with a lower number.

`local.cfg` (see `local.cfg.example`, not in Git) can give a development build a Wi-Fi to join
without setup. The log is on the USB serial line at 115200 baud (`espflash monitor`).

To try the web installer with a local build: copy `installer/index.html`, `out/<board>.json` and
`out/…-full.bin` into one folder, run `installer/tools.sh <folder>` (it adds ESP Web Tools in
the pinned version) and serve the folder on `localhost` (browsers allow USB access only there
or with https).

A rahmen server installs from its own web app as well (**Settings › Frame**), where the browser
allows it: on `localhost` or over https. A self-built server takes `out/…-full.bin` from its
data folder as `firmware/<board>-full.bin`.

## Adding a board

Nobody should flash a driver that never painted a real panel, so a board is added by someone
who has one on the desk, and is called untested everywhere until it has run there.

1. **Server**: an entry in `src/panels.rs` (size, inks, battery curve, `kind`).
2. **Display**: if the panel type is new, a driver in `src/display/` with the same functions as
   `spectra6_7in3.rs` and `bw_7in5.rs` (`init`, `begin`, `takes_frame_bits`, `start_frame`, `write`,
   `refresh`, `show`, `sleep`) and the constants `WIDTH`, `HEIGHT`, `BITS`, `FRAME_BITS` (more than
   `BITS` if photos may come with more inks), `ROW_BYTES`, `Ink`. The codes and their bits are those
   of the server's ink set (`src/inks.rs`).
3. **Board**: a module in `src/board/` like `seeed_e1002.rs`, which shares
   `seeed_e100x.rs` with the E1001 (pins, battery measurement, the
   button that wakes it, `KIND` as on the server), a cargo feature of the same name in
   `Cargo.toml`, and two lines in `src/board/mod.rs`.
4. **Builds**: the board in the `matrix` of `.github/workflows/firmware.yml` and
   `release.yml`, and an `<option>` in `installer/index.html`.

The texts the panel draws itself (`src/text.rs`) assume 800×480; another size needs a look there.
The partition table (`partitions.csv`) assumes 8 MB of flash or more.
