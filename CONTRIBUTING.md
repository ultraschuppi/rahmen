# Contributing

You are very welcome to build on rahmen. Other frames, other data sources, other countries' public
holidays, new tiles: go for it.

## The way it works here: fork, build, then share

1. **Fork the repository and build your addition there.** Use it on your own frame for a while.
   You do not need to ask anyone first, and you never have to wait for me.
2. **When it works well and you think others would like it, open a pull request.** Mention in the
   README of your fork what it adds, so others can find it even if it never comes back here.
3. If you are planning something big, an issue with a short sketch first can save you work: I can
   say early whether it fits.

rahmen is maintained in spare time, for one household's frame. I read pull requests when I find the
time, and I take the ones that are finished, tested and fit the project. I may decline or leave
alone what needs a lot of back-and-forth, adds much to maintain, or does not fit, without a long
explanation. That says nothing about your work; your fork keeps it alive either way.

## What a pull request that gets merged looks like

- It does one thing, and it already runs on a real frame (or says what was tested and how).
- It is complete: tests pass (`cargo test --release`, CI runs it), new texts exist in English and
  German, and the guides in `docs/` say how to use it if users need to know.
- It stays focused: mass reformatting and drive-by refactorings will be closed.
- It keeps what works: local use without any cloud account, sign-in rules, no personal data.

### Using AI tools

Using AI tools to write code, tests or texts is fine. But a pull request is yours, as a whole,
whoever or whatever wrote it:

- You own everything in it: that it works, that it is safe, that its licences fit (no code copied
  from projects with incompatible licences), and that it contains no private data.
- You have run it on your own setup, and you stand behind it when questions come up in review.
- Say in the pull request that AI tools helped, and how much. That is not held against anyone; it
  just helps reading.

Pull requests that look generated and unchecked (invented APIs, changes the description does not
explain, many unrelated edits, no sign of a real test) get closed without discussion.

Bug reports and questions are welcome as issues at any time. For a bug, please give the rahmen
version (Settings › Version and updates), what you did, what happened, and the relevant lines from
Settings › Log, without passwords, calendar links or other private data.

## Building and testing

```sh
cargo build --release      # web/ is embedded with include_str!: rebuild after changing JS or CSS
cargo test --release
./target/release/rahmen     # listens on 0.0.0.0:8765, data in ./rahmen-data (RAHMEN_DATA, RAHMEN_LISTEN)
cargo zigbuild --release --target armv7-unknown-linux-musleabihf   # static build for a Pi
```

`tests/panel_compat.js` runs the frame app's real logic against a running server (connect, fetch
a picture, 304 on the next wake, sleep time):

```sh
TESSERAE_APP=/path/to/tesserae.em32dx/app node tests/panel_compat.js http://localhost:8765
```

Example pictures of the info column: `cargo test --release preview_placeholder -- --ignored --nocapture`
(`RAHMEN_PREVIEW_PHOTO=photo.jpg` for a real photo instead of the gradient; the README pictures are made that way).
Without a frame: `GET /info-preview?layout=quarter|strip|photo&when=morning|afternoon|evening` renders the
info picture with the server's real data.

Screenshots in the guides: `python3 tools/screenshots.py` (`py` on Windows; after `cargo build --release`) starts a
server on an empty data folder, fills it with invented data and writes `docs/img/*.png` with a
headless Chrome or Edge. Run it again when a page it shows has changed; never put a screenshot of
a real household into the repository.

## Conventions

- Code comments in English.
- Two languages, English by default and German: texts are written as pairs in the code,
  `tr!("Saved", "Gespeichert")` in Rust (language of the request), `trh!(…)` for the picture and the
  log (household language), `t('Save', 'Speichern')` in `web/app.js`. See `src/i18n.rs`. Never base
  logic on display texts.
- The README and the guides in `docs/` are in English only. The README stays short (what rahmen is,
  the frames, getting started); how to set up and use something goes into a guide.
- Bump `info::VERSION` when the drawing of the info picture changes (render cache).
- New data routes go behind sign-in (the `ui` router in `src/main.rs`); routes for the frame stay
  LAN-only (`auth::lan_only`).
- Releases: a tag `vX.Y.Z` equal to the version in `Cargo.toml` builds and publishes everything.

## Adding a data source

A new source describes itself in one file under `src/sources/` with a `registry::Def`:
- the fields the web app asks for, each `Text`, `Lines` or `Secret`;
- the hosts it may reach;
- how often it is fetched;
- how it fetches;
- the `rahmen.<id>` tiles it makes from what it fetched.

Add it to `registry::ALL`; `src/sources/github.rs` is the example.

Its settings live in `settings.sources.<id>`. The registry does the rest:
- the page under Info;
- the status line;
- masking `Secret` fields towards the web app;
- keeping them out of `settings_get` and `settings_set`.

It reaches the network only through the `registry::Client` it is given: https to its `hosts`, no redirects. Its secrets cannot go anywhere else.
