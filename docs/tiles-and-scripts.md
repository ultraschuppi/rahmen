# Tiles from scripts and assistants

A small panel with pages of its own shows **tiles**: a number with its course, a list, a status,
a text ([Pages and tiles](pages.md)). You fill them by hand under **Info › Tiles**, or
something else pushes them to the server: a cron job on the work laptop, a home automation, an
AI assistant. This page is for that something else.

The addresses below use `raspberrypi.fritz.box`; put your server's name or address there.

## Access tokens

Whatever pushes needs an **access token** (Settings › Access › Scripts and assistants). A
token is shown once, can be revoked, and reaches as far as you say: `values` updates tiles of its
own, `tiles` also creates and deletes them, `all` reaches every tile, the pages and schedules
of the small panels, your pictures, the frame's programme and the settings. No token ever gets
a calendar link or a school login, or can change them; none installs or updates anything,
pairs a device or manages access. Below `all` a token sees only the
tiles it made itself, so not your appointments. A prefix such as `work.` keeps it to one area. Tokens also work from outside the house, so a work laptop can report in.
A token below `all` can also be allowed to **arrange one panel** (Settings › Access, under the
token): it may then add pages of its own and the times that show them, and set how the panel
hangs and its mains-power setting. Switching the mode (its own pages, or following the frame)
stays with you while your own pages are scheduled: a token switches only when nothing of yours
would show then, otherwise its pages wait until you switch in the web app. Your pages and times stay as they are: it can't change,
rename, reorder or schedule them, and where one of its times meets one of yours, its page shows.
Its pages can only be boards of tiles it filled itself, so no photos and none of your
appointments, and it reaches no other panel. Each of its times holds until the next time in the
schedule, yours included. Its pages and times count towards the panel's limits of 12 pages and
24 times, which it shares with yours. If you change one of its pages (what it shows) or one of
its times in the web app, it becomes yours. In the web app its pages say which token made
them; you can change or remove them like your own. You take the permission away on its own,
without revoking the token; the pages it made stay until you remove them.

With `panels_configure`, such a token's `pages` are only its own: sending them replaces the pages
it made before, and sending none removes them along with its times. A page of its own that one of
your times names stays until you remove that time. Its `schedule` likewise replaces only the times
it made, each of which must name one of its pages. `mode` is refused when the switch would show
a page it didn't make: to its own pages while one of your times is scheduled, or back to following
the frame unless that shows a board of its own tiles.

## Pushing a tile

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

## Operations: HTTP, shell, MCP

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
`recipes_list`, `recipes_import`, `recipes_add`, `recipes_plan`, `recipes_set`, `recipes_show`, `recipes_hide`, `recipes_preview`
([Recipes](recipes.md)), `log_get`, `settings_get` and `settings_set`. Settings come without calendars' links and school
logins, and `settings_set` takes only what changes:

```sh
rahmen api settings_set settings='{"schedule": {"paused": true}}'
```

Such a token also fetches the pictures themselves (`/photos/<id>/image`) and adds one with
`POST /api/photos`; nothing else of the web app's API.

## Connecting an assistant (MCP)

An assistant that speaks **MCP** connects in one of two ways: with a token in the
`Authorization` header, or by signing in itself. For the second it only needs the address; rahmen
then opens its sign-in in your browser and asks how far the assistant may reach (OAuth 2.1 with
PKCE; dynamic client registration and client metadata documents). What it gets is listed under
Settings › Access like any token and can be revoked there. Most applications insist on HTTPS for
this, so use the Tailscale address ([From outside](from-outside.md)); with a pasted token plain HTTP at home is enough.

```sh
claude mcp add --transport http rahmen https://<your-pi>.<tailnet>.ts.net/mcp
```

## Limits

Per token: 1200 calls an hour, 200 tiles, 16 kB per call. Deleted tiles wait 30 days in the
trash (Info › Tiles › Deleted tiles). Creating, deleting and changing a panel's pages are noted
in the log with the token's name.
