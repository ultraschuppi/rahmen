# Recipes on the display

While you cook, a recipe can take the place of the picture: ingredients on one side, the numbered
steps on the other, in type as large as fits.

1. **Write it down once.** In the web app, **Now › Recipes › New recipe**: a name, a line about
   servings and time, the ingredients and the steps, one per line. The steps get their numbers by
   themselves; a line ending in a colon becomes a heading (“For the sauce:”). The page shows how
   it will look.
2. **Tap “Show”** and choose for how long (three hours unless you say otherwise) and, with several
   displays, on which one.
3. **Press the button on the display**, the green one on a reTerminal. The displays sleep and
   cannot be called; the button wakes them and they fetch the recipe. Without a press it appears
   when the display wakes next anyway; a panel set to
   [mains power](pages.md#on-mains-power) has it within a minute or so.

When the time is over the display wakes up and shows its normal picture again. Earlier: tap
**Take it off** and press the button once more.

A recipe too long for a small panel on battery gets several pages, and the button turns them; the
ingredients stay visible beside the steps. The large frame, panels on mains power and displays
with a [picture address](picture-address.md) do not turn pages: they use smaller type instead,
and say so if even that is not enough.

Scripts and assistants with a token of scope `all` can write recipes and put one on a display:
`recipes_list`, `recipes_set`, `recipes_show`, `recipes_hide`, `recipes_preview`
([how](tiles-and-scripts.md)). Deleting one is for people only.
