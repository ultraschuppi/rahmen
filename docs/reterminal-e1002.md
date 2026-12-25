# Seeed reTerminal E1002

A small colour panel (7.3″ Spectra 6, 800 × 480, battery) that stands on a shelf or hangs on a
wall, next to a large frame or on its own. It runs rahmen's own firmware
([`firmware/`](../firmware/README.md)); there is no certificate and no app to sign.

**You need:** rahmen running ([Installing rahmen](install.md)) and a USB-C cable that carries
data. The firmware goes on over USB from a browser: Chrome or Edge on a computer, or Chrome on an
Android phone. iPhones, Firefox and Safari cannot reach USB devices.

## Which way for you

| You have | Start from |
|---|---|
| The address from outside (https) | **the web app**, on a computer or an Android phone. The shortest way: the panel is connected without asking. *Needs the [address from outside](install.md#1-choose-at-home-only-or-also-from-outside).* |
| rahmen at home only | **the [installer page](https://ultraschuppi.github.io/rahmen/)** on a computer. The web app links to it at the same place. |
| A panel that already has rahmen's firmware | nothing: it opens its own Wi-Fi, see [Without USB](#without-usb) |

Browsers only let a page use USB when it was loaded over https. That is why the web app can do
it at its https address and not at `http://…:8765` at home, and why the installer page (https,
on GitHub Pages) works for everyone.

So far the phone way was run with one Android phone and one panel, from the web app. The
installer page was run from a computer; if you try it from a phone, tell us in an
[issue](https://github.com/ultraschuppi/rahmen/issues) how it went.

## From the web app

1. Plug the panel into the computer, or into the phone's USB-C port.
2. Open the web app by its https address and go to **Settings › Frame › Add a small panel ›
   Set up a panel from here**. The server fetches the firmware that belongs to its version.
3. Press **Install** and choose the panel in the browser's list.
4. The page asks for your Wi-Fi (the password can be shown while you type). The panel joins it
   and finds the server on your network by itself.
5. The panel is connected without asking; the web app waits for it and opens its page. That
   holds for the one new panel that reports within 15 minutes of pressing Install.

## From the installer page

<img src="img/add-small-panel.png" width="300" alt="Settings › Frame › Add a small panel, as it looks at home: a button that opens the installer">

1. Plug the panel into the computer.
2. Open the [installer page](https://ultraschuppi.github.io/rahmen/), press **Install** and
   choose the panel.
3. The page asks for your Wi-Fi. The panel joins it and finds the server by itself.
4. The web app shows “A frame is calling in” → **Connect**. The panel shows a code that leads
   there.

## Without USB

A panel that already has the firmware opens its own Wi-Fi `rahmen-setup` and shows a code to
scan; a page there asks for your Wi-Fi. If the panel cannot find the server (some networks keep
devices apart), enter the address on that page (`http://raspberrypi.fritz.box:8765`).

Hold a white button while pressing the green one to get back to this setup.

## What it shows

The panel follows the same schedule as the frame and shows the same photo, cut to its shape,
without the information column. It can also show something of its own: boards of tiles, or a
photo with a strip of tiles under it, each at its own times. See [Pages and tiles](pages.md).

It may stand upright or upside down: say so under **Settings › Frame**. Photos get their portrait
crop, and pages of tiles are laid out for the narrow shape.

## Good to know

- **Updates:** a server installed from a release fetches the firmware that belongs to its version
  and updates its panels over Wi-Fi when they wake.
- **“A panel asks to be connected again”:** a panel that lost its settings (for example after
  installing again with “erase”) has to be connected again. If nobody reset the panel, do not
  connect; something else on your network is using its name.
- **On mains power** the panel can look for changes every minute: see
  [Pages and tiles](pages.md#on-mains-power).
