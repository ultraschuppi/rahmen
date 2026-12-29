# Seeed reTerminal E1001

The black and white sister of the [reTerminal E1002](reterminal-e1002.md): 7.5″, 800 × 480,
battery, the same board and buttons behind another display.

> **Untested.** The firmware follows the examples of the maker and of the
> [GxEPD2](https://github.com/ZinggJM/GxEPD2) library, but has not painted a real E1001 yet. If you
> try it, tell us in [#31](https://github.com/ultraschuppi/rahmen/issues/31) how it went.

## Setting it up

Exactly as described for the [E1002](reterminal-e1002.md): over USB from the web app or the
installer page, on a computer or an Android phone. Its power switch on the back has to be on.

**Choose the right panel**: the web app has a button for each of the two, the installer page a
list. Both take either firmware, but the wrong one shows nothing useful. If that happened, install
the right one the same way and let it erase the panel.

## What is different

- **Photos** are dithered in black and white, without greys.
- **Tiles** say with the filling of a box what the E1002 says with its colour: empty is OK,
  hatched a warning, full a problem, half full something running. The word or the value stands
  beside it as always. Pages need no change for it.
- **A new picture** takes a few seconds instead of half a minute; the screen flashes black and
  white meanwhile.

A new panel follows the frame's schedule and shows its photos. If your E1002 has
[pages of its own](pages.md), the E1001 does not take them over: set them up for it under
**Settings › Frame › Pages and schedule**.
