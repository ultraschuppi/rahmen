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
  `web/app.js`. See `src/i18n.rs`. Never base logic on display texts. README in English with a
  German quick guide.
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
- Ski resorts: bergfex snow reports, found by name from the country index (cached daily). bergfex
  sits behind Cloudflare: curl gets 403, the server's ureq/rustls client gets the page.

## Picture layout (`src/info.rs`)

One design: a 640 px column on the right with tiles (weather with hourly strip, second place, ski
resorts; timetable per child; homework; calendar with Today / Tomorrow / „The next days“). Tiles
have no titles; `Dense` levels tighten everything before anything is dropped; the calendar is never
dropped. In the afternoon „Today“ goes first when space runs out, then „The next days“; „Tomorrow“
stays. Evening picture (from `sched::EVENING`, default 20:00): weather, appointments and timetable of
the next (school) day. The column only appears when there is something to show; otherwise the photo
with a weather overlay. Add new elements to the column (`draw_quarter`) or the overlay
(`render_overlay`), no new layouts. Bump `info::VERSION` when drawing changes. Battery: last
reported level as days left, bottom right.

## Frame and network

- The frame installs its app from the address entered on it (`http://<server>:8765/install`); the
  server remembers that host (`net::note_frame_host`, kv `frame.host`) and builds the app with it.
- Frame app signing: `src/tizen.rs` (signature XML byte-for-byte like Tizen Studio's), Samsung
  certificates via `src/samsung.rs` (sign-in only accepted at `http://localhost:4794/signin/callback`,
  hence the helper script), DUID via the sdb protocol (port 26101, `shell:0 getduid`).
- The frame fetches `/install/sssp_config.xml` on every start; four failures show „Cannot reach
  Tesserae“. A missed wake-up is reported 20 minutes after `next_wake`.

## Small panels (`src/panels.rs`)

A device whose `kind` is listed there (so far `seeed_e1002`, 800×480, tafel firmware) pairs like
the frame but uses only `discover` and `frame`: the frame request carries its telemetry as query
and answers with the raw picture and `X-Sleep-Seconds`. It follows the one schedule and gets the
slot's photo without information (`Sched::ensure_small_render`, files `<key>-e1002.bin`). The
pages' `panel` in `/api/state` stays the large frame; `panels` lists all. Battery shown in the
picture and its history are the large frame's only.

## Web app (`web/app.js`)

Tabs: Now, Schedule, Pictures, Info, Settings. Info and Settings are overviews with one row per
area. Pages that change settings use `settingsPage()`. Pictures can be dropped on any page; Android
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
