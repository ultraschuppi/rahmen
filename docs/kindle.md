# An old Kindle as a display

> **Untested on hardware.** Nobody has run this on a Kindle yet. If you try it, please
> [open an issue](https://github.com/ultraschuppi/rahmen/issues) and tell us the model and what
> happened.

An old Kindle can show rahmen's picture through a [picture address](picture-address.md): rahmen
serves a finished 16-grey PNG at an address on your home network, and a small script on the
Kindle fetches it and puts it on the screen.

This needs a **jailbroken** Kindle. rahmen does not ship a jailbreak and does not explain one: that
work belongs to the Kindle community, and whether a model can be jailbroken depends on its
firmware version, which changes. Jailbreaking voids the warranty and can go wrong; read the
community's pages first and decide for yourself.

## Which Kindle, which picture address

| Kindle | Screen | Choose in rahmen |
|---|---|---|
| Kindle 3 (Keyboard), Kindle 4, Kindle Touch, Kindle Basic (7th, 8th, 10th generation) | 600 × 800 | Kindle, 16 greys, 600 × 800 |
| Kindle Paperwhite 3 and 4, Kindle Voyage, Kindle Oasis 1, Kindle Basic 2022 and 2024 | 1072 × 1448 | Kindle, 16 greys, 1072 × 1448 |

Other Kindles (Paperwhite 1 and 2: 758 × 1024; Oasis 2 and 3: 1264 × 1680; Paperwhite 5 and
later) have other screen sizes and no preset yet. Open an issue if you have one and can test.

The picture is in the Kindle's own portrait orientation. By default the Kindle stands upright;
under **Settings › Frame** you can set it to hang another way. The names there are those of the
large frame; for a Kindle they mean:

| Settings › Frame | The Kindle |
|---|---|
| Portrait (rotated right) | stands normally (the default) |
| Portrait (rotated left) | stands upside down |
| Landscape | lies on its side, its top to the left |
| Landscape, upside down | lies on its side, its top to the right |

## Community pages

- [kindlemodding.org](https://kindlemodding.org/): which jailbreak fits which model and firmware
  (see its jailbreak wizard), and how to install KUAL and a hotfix so the jailbreak survives updates.
- [MobileRead Kindle forum](https://www.mobileread.com/forums/forumdisplay.php?f=150): the
  long-standing place for questions about Kindle hacks.
- [FBInk](https://github.com/NiLuJe/FBInk): a tool that draws images on the Kindle's screen
  (`fbink -g file=…`). Many KUAL packages include it.
- [eips](https://wiki.mobileread.com/wiki/Eips): the Kindle's own screen tool (`eips -g file.png`),
  present without anything extra. It does not scale: the picture must have the screen's exact size,
  which is what the presets give.
- [kindle-dash](https://github.com/pascalw/kindle-dash): a dashboard for the Kindle 4 that sleeps
  between pictures and wakes by the clock, a good model for running on battery. Check its licence
  before copying from it.

## The script

[`contrib/kindle/rahmen-kindle.sh`](../contrib/kindle/rahmen-kindle.sh) fetches the picture and
repaints only when it changed:

- With `curl` it sends the ETag of the last picture; the server answers `304` when nothing is new,
  and the screen is left alone. Without `curl` it uses `wget` and compares the file instead.
- A download that breaks off is never shown: the picture is only taken when the transfer
  finished and the answer was `200`.
- With `wget` it gives up on a stalled connection after 60 seconds (`-T 60`) and reads
  `X-Sleep-Seconds` (`-S`), but only if the Kindle's wget offers these options; some old busybox
  builds lack them. Without `-T` a stalled connection can hold the script until the connection
  drops; without `-S` it waits 5 minutes between fetches.
- It repaints only on `200`; `204` (nothing to show yet) and errors keep what is on the screen.
- It waits as long as `X-Sleep-Seconds` says (between 1 and 60 minutes; 5 minutes when it cannot
  read the header) and asks again.
- It draws with FBInk when it finds it, else with `eips`.

Copy it to the Kindle (for example to `/mnt/us/rahmen/`), put your picture address in
`RAHMEN_PICTURE` at its top, and start it from KUAL or a terminal:

    sh /mnt/us/rahmen/rahmen-kindle.sh &

The Kindle's own screen saver and sleep will cover the picture or stop the script. Keeping the
Kindle awake and on its charger is up to you; the community pages above describe how people do it.
A Kindle that stays awake needs power: plan for a cable.

The picture address works only on your home network, like every picture address. It still shows
your family's photos and appointments to whoever has it: treat the copy on the Kindle like a
password.

Kindles from 2012 and older can no longer be registered with Amazon after a reset. Don't reset
one you want to keep using.
