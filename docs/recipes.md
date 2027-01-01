# Recipes on the display

While you cook, a recipe can take the place of the picture: ingredients on one side, the numbered
steps on the other, in type as large as fits.

1. **Paste the link** to a recipe under **Now › Recipes** and tap **Fetch recipe**. Only title,
   servings, time, ingredients and steps are kept, nothing of the page around them, and you see
   how it will look. It works with [Chefkoch](https://www.chefkoch.de),
   [Emmi kocht einfach](https://emmikochteinfach.de), [Einfach Backen](https://www.einfachbacken.de)
   and [Einfach Kochen](https://www.einfachkochen.de). On Android you can
   [share the page from Chrome](#sharing-from-the-phone) instead of copying the link.
2. **Tap “Show”** and choose for how long (three hours unless you say otherwise) and, with several
   displays, on which one.
3. **Press the button on the display**, the green one on a reTerminal. The displays sleep and
   cannot be called; the button wakes them and they fetch the recipe. Without a press it appears
   when the display wakes next anyway; a panel set to
   [mains power](pages.md#on-mains-power) has it within a minute or so.

**Done cooking?** On a reTerminal on battery, press the button again: the normal picture is back.
A recipe of several pages turns them first, and the line at the bottom says what the next press
does. Everywhere else tap **Take it off** in the web app. Without either, the display goes back by
itself when the time is over.

## Sharing from the phone

On Android: open the recipe in Chrome, **⋮ › Share › rahmen**. rahmen opens with the link filled
in; tap **Fetch recipe** and go on with “Show” as above. If the recipe was fetched before, you get
the one in your list, with your changes.

This needs the web app installed on the phone, and for that the address
[from outside](from-outside.md#3-on-the-phone).

**rahmen only shows up for pictures?** Then the app on the phone is from before 0.10.0, when it
took pictures only. Chrome renews installed web apps by itself, but in its own time; uninstalling
it and installing it again from Chrome's menu does it at once.

On an iPhone, copy the link and paste it under **Now › Recipes**; the
[Shortcut](iphone-shortcut.md) sends pictures only.

## Planning what to cook

Under **Now › Recipes** the 📅 beside a recipe plans it for a day. Add the tile **Recipe of the
day** to the [column](information.md#what-the-column-shows), and the large frame shows it on
that day: in the morning the dish with its ingredients, for the shopping; at midday and in the
evening the whole recipe with its steps.

The column is narrow, so the recipe is set smaller to fit, and takes the place of tiles below it
that are not kept. One that is too long even then shows its ingredients only, on a very full day just its name; for the steps, put
it on the whole display with “Show”. Small panels can show the dish and its ingredients as a tile
of their own pages (`rahmen.recipe`).

## Many at once: export and import

Paste several links, one per line, and **Fetch recipe** gets them all. At the bottom of the page
**Export all** saves every recipe into one JSON file, as a backup or for somebody else's rahmen,
and **Import a file** reads it back. What is there already is skipped. The plan is not part of
the file. Files of other recipe apps work too, when they hold schema.org recipes as JSON.

## Good to know

Every recipe stays in the list for the next time, and you can change it there (halve the amounts,
drop a step). One from elsewhere you enter by hand: ingredients and steps one per line; the steps
get their numbers by themselves, and a line ending in a colon becomes a heading (“For the sauce:”).

rahmen fetches the one page you name, when you tap, for your own kitchen; it does not search or
collect recipes.

A long recipe gets smaller type, a lower title and, lying, if need be two columns of ingredients, so
that it stays on one page; the large frame holds even long ones whole. A recipe too long for a small panel on battery gets several pages, which the button turns; the
ingredients stay visible beside the steps. The large frame, panels on mains power and displays
with a [picture address](picture-address.md) do not turn pages: they use smaller type instead,
and say so if even that is not enough.

Scripts and assistants with a token of scope `all` can fetch or write recipes and put one on a display:
`recipes_list`, `recipes_import`, `recipes_add` (many at once), `recipes_plan`, `recipes_set`, `recipes_show`, `recipes_hide`, `recipes_preview`
([how](tiles-and-scripts.md)). Deleting one is for people only.
