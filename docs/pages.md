# Pages and tiles

A small panel (reTerminal [E1002](reterminal-e1002.md) or [E1001](reterminal-e1001.md)) or a display with a
[picture address](picture-address.md) shows the frame's photos by default. It can show something
else. Under **Settings › Frame › Pages and schedule** you switch it to *Its own pages*:

- A **page** is a board of up to six tiles, or a photo from the library with up to three tiles
  in a strip under it. On a board the first tile can *lead*: it gets a column of the full height
  (for a long list), with up to four tiles beside it.
- The **schedule** is a list of times, each naming a page: the work board every 30 minutes from
  08:00 to 17:00 on weekdays, a photo at 19:00. The panel sleeps in between and only redraws when
  the page has changed.
- A **tile** is a small piece of information: a number with its course, a list, a status, a
  text. States are `ok`, `warning`, `problem` and `busy` (something running); on black and white
  they are an empty, a hatched, a full and a half-filled box.

The server brings tiles of its own from the Info tab, each once its source is set up there:
- `rahmen.weather`, `rahmen.today`, `rahmen.tomorrow`;
- `rahmen.waste`: the next pickup of every bin; from noon on, today's pickup counts as done;
- `rahmen.trip`: the next holiday with its countdown, weather, snow and due reminders;
- `rahmen.homework`: what is due on each child's next school day, at any time of day (the large frame's column shows homework only in the afternoon);
- `rahmen.timetable.<child>`: one per child, with the child's name in small letters (`rahmen.timetable.mia`; a second child of the same name gets `-2`). It shows the note first, then the lessons by their period numbers, cancelled and changed ones marked. On a day without lessons it shows that child's next school day, and from 18:00 on the next day's;
- `rahmen.recipe`: the dish [planned](recipes.md#planning-what-to-cook) for today with its ingredients, once there is a recipe;
- `rahmen.github`. All others you fill yourself under **Info › Tiles**, or let a script or an
assistant fill them.

The same tiles can stand in the large frame's column: you list them under **Info › Column next to the picture** (see [Information beside the picture](information.md)). A key you list before anyone has delivered it stays empty until then. The first token with scope `tiles` whose prefix allows that key may create it, and the tile then belongs to that token.

## On mains power

A switch on the same page, for panels with rahmen's firmware: the panel looks every minute and
shows a changed page within minutes, but at most one new picture every five minutes (you can go
down to three on Spectra 6, as its maker recommends; a black and white panel may change every
minute). A new page or a change you saved shows at
once. If its battery runs down after all, it gets the normal times until it charges, and the log
says so. (The E1001 and E1002 do not report charging, so they are judged by a falling level.)

## Tiles from scripts and assistants

A script or an AI assistant fills tiles and arranges pages with an **access token** (Settings ›
Access › Scripts and assistants), over HTTP, from the shell with `rahmen api …` or as an MCP
server at `/mcp`:

```sh
curl -X PUT http://raspberrypi.fritz.box:8765/api/tiles/work.open_prs \
  -H "Authorization: Bearer rt_…" \
  -d '{"kind": "number", "label": "Open PRs", "value": 12, "good": "down"}'
```

What a token reaches, the tile kinds, all operations and connecting an assistant:
[Tiles from scripts and assistants](tiles-and-scripts.md).
