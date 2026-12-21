# Contributing

rahmen is a small project maintained in spare time for one household's frame. Please keep that in
mind.

## Issues: welcome

Bug reports, questions and ideas are welcome as issues. For a bug, please give the rahmen version
(Settings › Version and updates), what you did, what happened, and the relevant lines from
Settings › Log. Leave out passwords, calendar links and other private data.

## Pull requests: only for an agreed issue

Please **open an issue first** and wait until the maintainer agrees to a change there. A pull
request needs to link that issue. Pull requests without an agreed issue, large refactorings,
reformatting, and changes nobody asked for are closed without review, however good they are.
Generated code is fine if you have read, run and understood every line of it yourself; mass-produced
pull requests are not.

A good pull request

- does one thing and stays small;
- passes `cargo test --release` (CI runs it);
- keeps every user-facing text in English and German (see below);
- changes no behaviour beyond what the issue says.

## Building and testing

```sh
cargo build --release      # web/ is embedded with include_str!: rebuild after changing JS or CSS
cargo test --release
./target/release/rahmen     # listens on 0.0.0.0:8765, data in ./rahmen-data (RAHMEN_DATA, RAHMEN_LISTEN)
cargo zigbuild --release --target armv7-unknown-linux-musleabihf   # static build for a Pi
```

Example pictures of the info column: `cargo test --release preview_placeholder -- --ignored --nocapture`.
Without a frame: `GET /info-preview?layout=quarter|photo&when=morning|afternoon|evening` renders the
info picture with the server's real data.

## Conventions

- Code comments in English.
- Two languages, English by default and German: texts are written as pairs in the code,
  `tr!("Saved", "Gespeichert")` in Rust (language of the request), `trh!(…)` for the picture and the
  log (household language), `t('Save', 'Speichern')` in `web/app.js`. See `src/i18n.rs`. Never base
  logic on display texts.
- Bump `info::VERSION` when the drawing of the info picture changes (render cache).
- New data routes go behind sign-in (the `ui` router in `src/main.rs`); routes for the frame stay
  LAN-only (`auth::lan_only`).
- Releases: a tag `vX.Y.Z` equal to the version in `Cargo.toml` builds and publishes everything.
