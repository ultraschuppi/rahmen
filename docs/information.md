# Information beside the picture

On a frame hanging in landscape the information is a column beside the photo; in portrait the
same tiles go into a strip below it. The column only appears when there is something to show;
otherwise the frame shows the whole photo with the weather as a small box in the corner.

All of it is optional and set up in the web app under **Info**.

## What the column shows

By default the column shows weather, timetable, homework and calendar. Under **Info › Column next to the picture** you choose its tiles and their order:
- the column's own four;
- the recipe planned for the day ([Recipes](recipes.md#planning-what-to-cook));
- tiles from sources such as GitHub;
- tiles your scripts fill (see [Pages and tiles](pages.md)).

When space runs out, everything first moves closer together. Then tiles go from the bottom of the list up, except those you keep. The calendar always keeps at least a heading and a line. A tile from a script appears once it has been delivered.

What you take out of the list no longer shows: without the calendar, appointments stay off the frame; without the timetable, lessons do. Only the household chooses the list, in the web app; access tokens and assistants cannot change it.

## What you can add

- **Weather** from [Open-Meteo](https://open-meteo.com) (choose the model, e.g. DWD ICON), with
  the next hours, sunrise and sunset, and a second place if you like.
- **Calendars**: any iCal address, e.g. the secret iCal address of a Google calendar. Multi-day
  entries (business trips, class trips) can be listed for the coming days.
- **Rubbish collection**: many councils offer an iCal subscription per address; paste it under
  Info › Calendars and waste collection and it becomes one line in the weather tile. The web app
  finds it by address for the AWB Landkreis Karlsruhe and, through the open
  [OpenERZ](https://openerz.metaodi.ch) API, for over 500 Swiss municipalities.
- **School (WebUntis)**: one login per child (tested with student accounts). Timetables, changes
  (red: cancelled, yellow: changed) and homework.
- **Holidays**: name, dates, destination and resorts; the countdown shows up beside the weather,
  the weather and snow at the destination from two weeks before, by the sea also the water
  temperature (Open-Meteo Marine). Reminders per holiday ("buy ski passes", 7 days before) appear
  in the tile from their day until departure; tick them off in the web app. A second holiday soon
  after the first shows below it with its countdown.
- **School holidays**: optionally a countdown to the next ones (Info › Vacations).
- **Ski resorts**: search by name (snow reports from bergfex for Austria, Germany, Switzerland,
  South Tyrol, Italy and France).
- **GitHub**: what went on in your repositories in the last 24 hours (issues, pull requests,
  comments), as the tile `rahmen.github` for a small panel's page
  ([Pages and tiles](pages.md)) or the large frame's column. Enter a read-only token
  under Info › GitHub (fine-grained, "Metadata: read"), and the repositories if not all of
  your own.

Public and school holidays come from [OpenHolidays](https://www.openholidaysapi.org) (no key,
about 35 countries with their regions; Settings › Times). Without a connection, Germany falls
back to its built-in public holidays.

## When the picture is made

The picture is prepared in the morning, in the afternoon (homework, tomorrow's timetable and
appointments) and in the evening from 20:00 (tomorrow), at the wake times you set.

## WebUntis: what to expect

- Schools decide what students may see; some only release the next school day. rahmen can show
  only what the school releases.
- If WebUntis has an outage or turns connections away (see status.untis.com), the web app says
  so; your login is fine then, try later.
- If only the school search is down, paste the address of your school's WebUntis page
  (`https://example.webuntis.com/WebUntis/?school=example`) into the search box or "WebUntis
  server".

## Webcams

Under **Pictures › ＋ Webcam** you add the address of a camera's still image. It is shown when
there are no pictures, on holiday days, or in turn with the photos; fetched shortly before the
frame wakes, with name and time on the picture, and replaced by a photo when it is dark or
unreachable.

Only use cameras whose operator allows it. Anyone signed in can make the server fetch any
http(s) address this way, addresses in your home network included (on purpose: your own cameras).

## Addresses at home

rahmen fetches what you enter (calendars, webcams, the WebUntis server) so that an internet
address can never lead it into your home network, not even by a redirect.

- A calendar on a NAS or a camera at home works when you enter it by its IP address or a home
  name (`nas`, `nas.local`, `nas.fritz.box`); with IPv6, addresses in the server's own prefix
  count as home.
- A home device under an internet name (`cloud.example.org`, `*.myfritz.net`, a `.ts.net` name)
  is treated as on the internet and refused if it resolves into the home network.
- rahmen follows a calendar's redirects to other servers, but never from https to plain http.
  A calendar link with a user name and password in it (`https://name:app-password@cloud.example.org/…`)
  is sent to its own server only, not on to another one.
- Everything rahmen fetches for the picture and the settings pages (weather, holidays, snow
  reports, calendars, waste and WebUntis, webcams, GitHub) connects directly and ignores
  `HTTPS_PROXY` and `HTTP_PROXY`: the check above applies to the address it connects to, and
  through a proxy that would be the proxy. A server that reaches the internet only through a
  proxy gets none of it. Only the update check (Settings › Version) and the check whether
  rahmen can be reached from outside use a proxy from the environment, as does the command
  line `rahmen api`.
