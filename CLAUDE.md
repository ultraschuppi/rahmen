# rahmen – notes for working on the project

Rust/axum server for the Samsung EM32DX (Spectra 6 e-paper, 2560×1440). The frame runs the Tizen
app from tesserae.em32dx (github.com/partridgeworks/tesserae.em32dx, MIT), embedded in `frame-app/`;
the server builds and signs it itself. Build, test and conventions: see `CONTRIBUTING.md`.
Machine-specific notes (addresses, deployment, personal preferences) belong in `CLAUDE.local.md`,
which is not in Git.

## Rules

- The repo is public: no personal data in tracked files (addresses, MACs, device IDs, tailnet names,
  names of family members or schools). Use neutral placeholders such as `raspberrypi.fritz.box`.
- Two languages, English by default and German: every user-facing text as a pair, `tr!(en, de)` in
  Rust (request language: `x-lang` from the web app, else Accept-Language), `trh!(…)` for picture and
  log (household language `settings.language`, preset by the first browser), `t(en, de)` in
  `web/app.js`. See `src/i18n.rs`. Never base logic on display texts. README and guides in
  English only; the README stays short, how-tos go into `docs/`.
- Contributions: forks welcome, pull requests when finished and tested; the maintainer picks freely (`CONTRIBUTING.md`).
- Untis passwords and calendar secret links are entered only in the web app, never in code or chat.

## Data safety

- `GET /api/settings` returns `{settings, mounts, states, battery_estimate}`; `PUT /api/settings`
  takes ONLY the inner `settings` object. A PUT with the outer wrapper resets everything to defaults
  and deletes stored passwords. Prefer the web app; when using the API, check calendar and kids
  count first and never save an empty kids list.
- Passwords come back masked („••••••••“) and are kept on PUT only if the DB has one.
- Never hold two `db.conn()` at the same time (mutex, the server hangs).

## Data sources (`src/sources/`)

- Weather: Open-Meteo, model selectable (DWD ICON), sunrise/sunset; optional second place.
- Calendars: iCal subscriptions, own parser (RRULE, EXDATE, RECURRENCE-ID, time zones).
- Rubbish collection: iCal per address; address search for AWB Landkreis Karlsruhe.
- WebUntis: one login per child. Schools decide what students see (JSON-RPC -7004 „no allowed date“,
  REST 403); with Untis errors think of the school's permissions or an Untis outage first.
- Public and school holidays: OpenHolidays (`src/holidays.rs`), cached per kind, region ("DE-BY")
  and year; Germany falls back to the built-in table offline. `info.school_holidays` adds a countdown.
- Holidays: `info.trips` (name, dates, place, ski resorts, `weekend`); countdown, weather and snow
  at the destination from 14 days before (`TRIP_DETAIL_DAYS`).
- GitHub (`src/sources/github.rs`): issues, pull requests and comments of the last 24 hours from
  each repository's events, hourly; shown only as the tile `rahmen.github`. The first source on
  `src/sources/registry.rs` (#68).
- Ski resorts: bergfex snow reports, found by name from the country index (cached daily). bergfex
  sits behind Cloudflare: curl gets 403, the server's ureq/rustls client gets the page.
- Every source reaches the network only through `registry::Client`: fixed hosts (https, exact
  match) or the hosts of the links the household entered, each connection checked by the guard
  after DNS (a link from the internet never leads home), https never handed on to http, and
  nothing that carries a password, token or login follows a redirect to another host. A source
  describes its fields in the registry: secret fields and links are masked towards the web app
  („host/••••“) and never pass `settings_get`/`settings_set`; its settings live in
  `settings.sources.<id>`. New sources go there.

## Picture layout (`src/info.rs`)

One design: a 640 px column on the right made of tiles, in the order of `display.column` (#68).
Without a list it shows the column's own four, all kept: weather (hourly strip, second place, ski
resorts, holidays); timetable per child; homework; calendar with Today / Tomorrow / „The next days“.
Only the household sets the list, in the web app; `settings_set` refuses it, so tokens and agents
cannot change it. Besides the own four it takes a source's `rahmen.<id>` tile or any tile a script
fills, drawn at the column's size by `board::draw_in_column`, left out until delivered and drawn
only where it fits whole. When space runs out, the `Dense` levels tighten everything first; then
tiles go from the bottom of the list up, never a kept one. The calendar takes the room left after
the tiles below it, but always keeps a heading and a line. In the afternoon „Today“ goes first,
then „The next days“; „Tomorrow“ stays. What the household leaves out of the list does not show.
Evening picture (from `sched::EVENING`, default 20:00): weather, appointments and timetable of the
next (school) day. The column only appears when a listed tile has something to show; otherwise the
photo with a weather overlay. A frame hung in portrait gets the same tiles as a strip below the
photo (`Layout::Strip`, two 720 px columns: the first tile and, if it fits, the second in the
first column, the rest in the second) – the one exception, decided by Tim on #2. New built-in
elements become tiles of the column (`col_tile`), no other new layouts. Bump `info::VERSION` when
drawing changes; the render key holds what a tile shows and whether it is old at the slot, not
when it was delivered. `golden_renders` compares two builds pixel for pixel. Battery: last
reported level as days left, small in the top right corner of the weather tile (bottom right only
when the column has no weather tile).

Photos on colour panels: `apply_tone`, then `into_ink_range` (tones between the black and the white
ink), then `quantize`, which takes colours the inks cannot mix to the closest they can (`Gamut`).
Bump `settings::PHOTO_VERSION` when this changes.

Straightening (`src/straighten.rs`): `photos.tilt`; read a photo through `Paths::picture` (the turned
copy), `Paths::original` only for the file itself. Crops are shares of the turned picture.

## Frame and network

- Every device hangs its own way (`devices.mount`, set under Settings › Frame; `Device::hangs`):
  a frame without one follows `settings.display.mount`, a small panel lies in landscape.
  `Sched::new` is the schedule as the main frame sees it (`Db::main_frame`: of the large ones
  that reported within 14 days the one seen first, else the one seen last; the web app's
  previews are its pictures), `Sched::hung` the same for another
  way of hanging. Pictures are made once per way (`Sched::frame_mounts`), not per device.
- The frame installs its app from the address entered on it (`http://<server>:8765/install`); the
  server remembers that host (`net::note_frame_host`, kv `frame.host`) and builds the app with it.
- Frame app signing: `src/tizen.rs` (signature XML byte-for-byte like Tizen Studio's), Samsung
  certificates via `src/samsung.rs` (sign-in only accepted at `http://localhost:4794/signin/callback`,
  hence the helper script), DUID via the sdb protocol (port 26101, `shell:0 getduid`).
- The frame fetches `/install/sssp_config.xml` on every start; four failures show „Cannot reach
  Tesserae“. A missed wake-up is reported 20 minutes after `next_wake`.

## Small panels (`src/panels.rs`)

A device whose `kind` is listed there (`seeed_e1002` in six colours, `seeed_e1001` in black and white, both 800×480) runs the firmware in
`firmware/` (a cargo project of its own with the ESP toolchain: boards in `src/board/`, see its
README; protocol changes touch both sides). The panel finds the server by UDP broadcast
(`src/discover.rs` ↔ `firmware/src/find.rs`; a connected panel only follows a server that
proves it knows the panel's token, which is why a small panel gets its token only once per
connecting) and is set up over USB by the web installer
(`firmware/installer/`, published as GitHub Pages by the release) or over its own Wi-Fi.
Where the browser allows USB (https or localhost) the web app flashes by itself
(`src/installer.rs`: ESP Web Tools in the version pinned in `firmware/installer/tools.sh`,
and `<data>/firmware/<kind>-full.bin`, both fetched when first asked for), and the next
new panel to report within 15 minutes of pressing "Install" is connected without asking
(`installer::expect`; one press, one panel). The
server offers `<data>/firmware/<kind>.bin` to panels with an older build (`src/firmware.rs`;
release servers fetch it from their release). It pairs like
the frame but uses only `discover` and `frame`: the frame request carries its telemetry as query
and answers with the raw picture and `X-Sleep-Seconds`. Battery shown in the picture and its
history are the large frame's only. The pages' `panel` in `/api/state` stays the large frame;
`panels` lists all.

A small panel standing upright or upside down is a `panels::Hung`: everything is drawn as seen
on the wall (480×800 upright) and turned into the controller's buffer in `Hung::pack`; the
firmware knows nothing of it. Upright, a board has fewer columns and a photo's strip one line
per tile (`board.rs` decides by `w < h`).

Photos may have more inks than a panel's plain format: `Small::grey` is the same panel with four
greys (E1001, two bits per pixel), used only when the frame request said `bits=2`
(`Hung::for_photos`; answer header `X-Bits`). Tiles always go out in the plain inks, and firmware
that says nothing always gets the plain format.

What it shows is decided in `src/pages.rs` (`pages::show`): by default it mirrors the frame (the
one schedule, the slot's photo without information, `Sched::ensure_small_render`, files
`<key>-e1002.bin`); `panel_config.mirror` is the one page it shows then, so the household can
put a strip of tiles under that photo or show a board instead. With `panel_config.mode = "own"` it has its own schedule, each time naming a
page: a board of tiles or a photo with a strip of tiles (`src/board.rs`, drawn in pure inks;
bump `board::VERSION` when drawing changes). Its photos are chosen with `Sched::choose` and kept
in `panel_slots`. The large frame is not configured there; its settings format is untouched.

## Recipes (`src/recipes.rs`)

A recipe (table `recipes`) that is shown (kv `recipe.showing`: one at a time, on one device or
all, for some hours) comes before everything else a device would get: `device::frame` and
`device::status` for the large frame, `pages::answer`/`show` for small panels and picture
addresses. The recipe appears when the button wakes the device, which then sleeps until `until`, not the next slot.
The one full-screen drawing besides photo, column and board; bump `recipes::VERSION` when it
changes. A panel on battery with our firmware turns pages by its button: the server takes a
request for the page it already has, well before its planned wake, as a press (only once it has
fetched the recipe since "Show"). After the last page a press takes the recipe off that panel. The rest shrink
the type instead. Slots are not marked as served meanwhile.

Recipes come from a link (`src/recipe_import.rs`, op `recipes_import`): Chefkoch and three more
sites, a fixed list of hosts through `registry::Client`, read from the schema.org JSON-LD of the
one page the household names. No search, no crawling, never the page's layout. `/share` hands a
shared link to `#/rezepte?link=…`, where a tap fetches it.

Which recipe is cooked when: table `recipe_plan`, one a day. The column tile `rahmen.recipe`
(`info::RECIPE`, only when the household lists it) shows it: in the morning the ingredients,
later the whole recipe where all of it fits (smaller type, in place of unkept tiles below), else
the ingredients, at the least its name. `DayData::dish` is filled only when the tile is listed.
Export and import: the web app's JSON file ↔ op `recipes_add`, in requests of up to 60 KB.

`src/source_check.rs` (off by default, Settings › Version and updates): weekly look at fixed
example pages of everything read from web pages (`recipe_import::look`, `ski::look`,
`waste::look`); a changed page, or one gone for days, gets a log entry and a filled-in issue a
person sends. `.github/workflows/recipe-sites.yml` does the recipe sites daily on GitHub, without
Chefkoch, which refuses GitHub's servers. A new site or scraped source needs its `look`.

## Tiles, tokens, operations

- `src/tiles.rs`: a tile has a key, a label and a kind the server draws (number, list, status,
  text). One vocabulary for every sender; add a kind there and in `board.rs`, never free layouts.
  `rahmen.*` are built from the sources and not stored.
- `src/tokens.rs`: access tokens with scope `values` < `tiles` < `all` and an optional key
  prefix; `Actor` (person or token) is set by `auth::require`. Tokens reach an allowlist
  (`auth::token_may`): `/api/op`, `/api/tiles`, `/mcp`, and with `all` the pictures themselves,
  uploading one and `/api/battery`. Never the settings routes (calendar links, stored
  passwords), lists with webcam addresses, installing, updating, pairing or access; a new
  route is closed to tokens until it is listed there. What agents may know or change of the
  rest are operations that leave secrets out (`settings_get`/`settings_set` never carry
  calendars or school logins; addresses go out as host only, `sources::without_paths`).
  Tokens work from outside the LAN. Tiles belong to a token by its name; below `all` a token
  reads only its own.
- `src/ops.rs`: every operation is defined once in `ops::ALL` and is then reachable as
  `POST /api/op/<name>`, as an MCP tool at `/mcp` and as `rahmen api <name>` (`src/cli.rs`, runs
  before the database is opened). New abilities for scripts and agents go there, not into new
  routes. Texts a person may see in the web app are `tr!` pairs; permission errors are English.
- `src/oauth.rs`: the authorization server for MCP clients (metadata, registration, consent
  page, token endpoint). What it issues are rows of `tokens` with an expiry and a refresh token.

## Web app (`web/app.js`)

Tabs: Now, Schedule, Pictures, Info, Settings. Info and Settings are overviews with one row per
area. Tiles (`#/kacheln`), a small panel's pages (`#/panel/<id>`) and the tokens in Settings ›
Access use the operations (`op()`), not routes of their own. Pages that change settings use `settingsPage()`. Pictures can be dropped on any page; Android
shares via the PWA share target (`/share`, needs HTTPS).

## Webcams (`src/webcam.rs`)

A webcam is a `photos` row with `source = 'webcam'` and its address and rule in the `webcam`
column, so crops, pinning and the trash work as for photos. The household enters the still-image
address itself; ship no search or scraper for webcam sites (bergfex & co. forbid it, issue #8).
`Sched::choose` applies the rule (`empty` / `trip` / `always`); `prepare_ahead` fetches it
`webcam::LEAD` before the slot wakes and gives the slot a photo when that fails or it is dark.

## Sign-in (`src/auth.rs`)

On the LAN a household password (Argon2, key `auth.password`); from outside only passkeys, set up at
home with a one-time code. „LAN“ = private sender address without forwarding headers and without a
`.ts.net` host. Open without sign-in: page, icons, `/api/auth*`; LAN-only without sign-in
(`auth::lan_only`): device API, `/install`, `/renders`. New data routes go into the `ui` router
(behind `auth::require`). Reset the password: `rahmen set-password`. Purely local use without
Tailscale must always work.
