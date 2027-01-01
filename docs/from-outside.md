# From outside

Without this page everything works at home. With it the web app gets an https address that also
works when you are away. What that adds is listed in
[Installing rahmen](install.md#1-choose-at-home-only-or-also-from-outside); in short: the web app
from anywhere, installing it on a phone, **Share → rahmen** on Android, and setting up a small
panel from the web app.

## What “from outside” means

- Tailscale runs **only on the server**, with Funnel. The web app is reachable at
  `https://<name>.<tailnet>.ts.net`; phones need no app and no account.
- That address is on the **public internet**. From outside, only passkeys (and the access keys you
  make for scripts or an iPhone) get in; the household password does not count there.
- The frame's own routes (`/install`, `/renders`, the device API) and picture addresses stay
  closed from outside.
- You need a Tailscale account (the free one is enough).

## 1. Open the way

**Settings › Access** walks you through it: it asks Tailscale on the server how far things are
(installed, signed in, handing the frame on) and shows the one next command, then the passkey.
It only reads; the commands you run yourself on the server:

```sh
curl -fsSL https://tailscale.com/install.sh | sh   # once; then sign in with the link it prints
sudo tailscale up
sudo tailscale funnel --bg 8765        # survives restarts; the first time it links to the admin page to allow Funnel
```

- On older systems such as Raspbian 9 the script gives up; take the static package from
  pkgs.tailscale.com instead.
- On a NAS, install Tailscale from its package centre. If rahmen runs in a container next to it,
  it cannot ask Tailscale and the checklist stays at the first step; the address works all the
  same.

## 2. A passkey for each phone

Once per device, started at home:

1. At home, on a device signed in with the password, open **Settings › Access › Set up a device
   for when away** and get a one-time code.
2. On the phone open the link or QR code (the `https://…ts.net` address), enter the code and tap
   **Create passkey**.

From then on that phone gets in from anywhere.

## 3. On the phone

- **Install the web app (Android):** in Chrome, menu › **Add to home screen › Install**.
- **Share → rahmen (Android):** after installing, **rahmen** appears in the share menu of Google
  Photos and the gallery. Shared pictures land in the library with the passkey's name, and the
  app says when a picture was there already. Android only offers web apps as share targets over
  https, which is why this needs the address from outside. Sharing a recipe's page from Chrome
  works too: [Recipes](recipes.md#sharing-from-the-phone).
- **iPhone:** Safari offers no share target for web apps, so an Apple Shortcut sends the picture
  instead. **Settings › Access › Share from iPhone** makes a key that can only add pictures and
  shows the address to post to. The steps: [Sharing pictures from an iPhone](iphone-shortcut.md).
  This also works at home only, with the home address.
- **Setting up a small panel:** with the https address the web app can put the firmware on a
  panel itself, also from an Android phone. See [Seeed reTerminal E1002](reterminal-e1002.md)
  (the [E1001](reterminal-e1001.md) goes the same way).

## Scripts and assistants

Access tokens work from outside too, so a work laptop can report in. An assistant that signs in
by itself (MCP with OAuth) usually needs the https address. See
[Tiles from scripts and assistants](tiles-and-scripts.md).

## Switching it off

```sh
sudo tailscale funnel --https=443 off
```

The web app then works at home only, as before. Passkeys stay stored and work again when you
open the way again under the same `ts.net` name; a passkey belongs to the name it was made for,
so under another name each phone needs a new one.
