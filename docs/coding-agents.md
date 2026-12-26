# Coding agents on e-paper

When several coding agents work in their own terminals, a small panel on the desk can show
which of them waits for you, what each worktree is doing and how your pull requests stand. The
pictures come from rahmen; what is in them comes from
[remora](https://github.com/ultraschuppi/remora), a terminal for running many agents at once,
and its companion program `remora-rahmen`, which fills four tiles. remora itself sends
nothing anywhere: only `remora-rahmen` does, and only while you run it.

remora's [contrib/rahmen/README.md](https://github.com/ultraschuppi/remora/blob/main/contrib/rahmen/README.md)
is the full guide, and its section "What leaves your computer" is what counts. This page is
the short version, seen from rahmen.

## What you need

- rahmen 0.7.0 or newer, with a small panel that shows pages of its own, such as the
  [Seeed reTerminal E1002](reterminal-e1002.md).
- remora and `remora-rahmen`, both built from remora's `main`, on the computer where the
  agents run. That computer may be away from home: tokens also work from outside, see
  [From outside](from-outside.md).

## The tiles

| Tile | Shows |
|------|-------|
| `remora.waits` | How many terminals wait for you; a problem as soon as one does. |
| `remora.sessions` | One line per worktree, the ones that want you first, with a mark for waiting, finished and not looked at, or working. |
| `remora.prs` | One line per open pull request: checks, review, comments. |
| `remora.watch.1` | The worktree you pinned, in detail. |

Every tile is valid for 15 minutes. When the computer, remora or `remora-rahmen` is off, the
panel shows the tiles as old rather than as the last good state.

## Set it up

1. **Build.** In remora's checkout: `cargo build --release -p remora -p remora-rahmen`.
   Restart remora afterwards: an older remora does not tell of pull requests, and the tile
   then says "this remora does not tell".
2. **A token.** In rahmen under **Settings › Access › Scripts and assistants**, make a token
   with reach `tiles` and the prefix `remora.`. Put it into the file `token` in
   `remora-rahmen`'s folder (`%APPDATA%\remora-rahmen` on Windows, `~/.config/remora-rahmen`
   elsewhere), not onto the command line. See [Tiles from scripts and assistants](tiles-and-scripts.md)
   for what a token can and cannot do.
3. **Try it.** `remora-rahmen show` prints the tiles and sends nothing;
   `remora-rahmen run --url http://raspberrypi.fritz.box:8765 --once` sends them once.
4. **Pages.** Under **Settings › Frame**, give the panel its own pages (see
   [Pages and tiles](pages.md)): a board with `remora.sessions` first as its *lead* tile,
   then `remora.waits` and `remora.prs`. On a 7.3-inch panel lying on its side, start
   `remora-rahmen` with `--lines 8`, so the quietest worktrees are the ones left out rather
   than the ones the panel cuts off at the bottom. A second page with `remora.prs` leading
   and `remora.watch.1` beside it, changing every few minutes, shows the pull requests in full.
5. **Let it run.** `remora-rahmen run --url …`, for example started at login. It sends a
   tile when it changed and all of them every 5 minutes; the panel redraws only when
   something changed.

## Good to know

- **A tile belongs to the token that made it**, by the token's name. A token with another
  name is refused when it writes to it, even with the same prefix. When you move
  `remora-rahmen` to another computer, take the token file along; a new token takes the
  tiles over only if you give it the same name as the old one.
- **What leaves your computer:** names of repositories, worktrees and branches, states, pull
  request numbers and counts of checks and comments, and for a terminal outside any
  repository the name of its folder. Never a terminal's title or note. `--short-names`
  sends initials instead of names.
- **An older rahmen** (before 0.7.0) gets at most 8 plain lines of text per tile;
  `remora-rahmen` notices this by itself. `--plain` does the same from the start and is not
  meant for a newer rahmen.
