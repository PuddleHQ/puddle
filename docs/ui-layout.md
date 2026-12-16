# UI layout

Rules for how every page, card, table and dialog uses the width of the window. The designs are
made for a 1280 px window and must hold from 1024 px to 3440 px; the 390 px rules stay as they are
(`e2e/narrow.spec.ts`). A wide window gets more on screen, never wider cells, wider cards or longer
lines.

Status: this page is the design. `Not built yet:` lines name what the code does not do yet; the
audit that led to it is `work/briefs/T-3592-layout-design.md` in the workspace repository.

## The frame

1. **One frame for every page.** `<main>` holds one frame, at most `--page-max-width` (100rem) wide,
   at the start edge next to the sidebar. Every page starts at the same left edge, so a heading does
   not move when the page changes. A 1920 px window fills the frame exactly (the sidebar and the
   padding take 19rem); a wider window leaves the rest empty on the right.
2. **Widths come from the frame, not the window.** The frame is a size container
   (`container-type: inline-size`); a page changes its columns with `@container`, never with
   `@media`, because the sidebar, a dialog and the density setting all change the room a page has.
   The one `@media` rule left is the 760 px one that moves the sidebar on top.
3. **Three steps.** The frame is `narrow` under 40rem, `regular` from 40rem and `wide` from 60rem.
   A 1024 px window is regular (45rem), a 1280 px window is wide (61rem). Nothing new appears past
   100rem.
4. **Type does not grow with the window.** The text size is the user's setting. Spacing has two
   steps: the page padding and the gap between columns are `--space-4` in a narrow frame and
   `--space-8` otherwise.
5. **The terminal and the editor are the exceptions:** they take the whole of `<main>`, with no
   frame.

Not built yet: the frame cap and the container (rule 1 to 3). Today `<main>` is either 56rem
(`.page-reading`) or the whole window, chosen per route in `frameFor` (`ui/src/lib/nav.ts`).

## Page templates

Every page uses one of four templates. The template is chosen where the route is declared
(`frameFor`), never by a width inside the page.

| Template | For | Width | Columns |
|----------|-----|-------|---------|
| Reading | a form, a text page, a first-run step | `--page-reading-width` (52rem) | one; a side panel beside it in a wide frame |
| Cards | an overview of one thing: a workspace, this computer, health | `--page-cards-width` (80rem) | cards of 20rem to 32rem, as many as fit |
| Table | a list of many things: workspaces, rules, activity, the inbox | the frame (100rem) | the table's own, see Tables |
| Split | a section with pages of its own: settings | a 14rem list and one of the three above | the list goes on top in a narrow frame |

6. **A line of text is at most 75 characters** (`max-width: 75ch` on prose, hints and error text),
   whatever the template.
7. **A side panel** (a summary, a preview, a status that follows the form) is 22rem wide and sits
   beside a reading column from a wide frame (60rem); below that it goes under the form. Its width
   is fixed: it does not shrink to make room and it does not grow.
8. **A field is as wide as its value, not as its column:** 8rem for a number with its unit, 20rem
   for a name, 32rem for a URL or a path. No field is wider than 32rem. A label sits above its
   field.
9. **A dialog has one of three widths:** 28rem (a question), 36rem (a form), 48rem (a table or a
   preview), and is never wider than the window less `--space-8`. It does not grow with the window.

## Cards

10. **A card has a minimum width for its designed content and a maximum of 32rem.** The designed
    content is the labels, the units and typical values: write it next to the width
    (`/* "Root disk", "12.4 of 64 GiB", a 6rem bar */`). A card whose designed content does not fit
    at its minimum is a bug in the minimum.
11. **Cards fill rows of equal columns:** `grid-template-columns: repeat(auto-fill, minmax(20rem,
    1fr))` inside the 80rem page gives one column at 1024 px, two at 1280 px and three from
    1680 px. A card that holds a table or a log spans the row (`grid-column: 1 / -1`).
12. **A card never grows past its column.** Every grid track that holds content the user or a
    server wrote is `minmax(0, ...)`, and every flex or grid item that holds such content has
    `min-width: 0`. `auto`, `max-content` and `fit-content` tracks are for designed content only.

## Tables

13. **Extra width shows more columns, not wider cells.** Every column is one of three kinds:
    - *fit*: a state, a count, a date, a size, the row's buttons. As wide as its widest designed
      value (`max-content`, or a width in `ch`); never grows.
    - *text*: a name, a host, a branch. `minmax(8rem, 20rem)`; it grows to 20rem and stops.
    - *long text*: a path, a URL, a reason, a command. `minmax(12rem, 40rem)`. One per table at
      most; it takes what is left up to its maximum.
    The table is as wide as its columns and no wider (`width: fit-content; max-width: 100%`), so
    past the sum of the maxima it stops and the frame's right side stays empty.
14. **A column has a priority.** Priority 1 columns are always there; priority 2 columns show from
    a wide frame (60rem), priority 3 from 80rem. Below its step a column's value moves to the
    row's second line or its detail, never away.
15. **Numbers are right-aligned with tabular figures**, sized for the largest value they can hold
    ("1,024 GiB", "100 %", "999+").

## Values the app did not write

A workspace name, a path, a host, a URL, a branch, an identity, an error from a server and any
text the user typed can be any length. No such value sets a width. Each place that shows one
states which of these it does:

16. **One line, cut with an ellipsis:** a value in a table cell, a heading, a tab, a chip or a
    button. `overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0`, and the
    full value on hover and on keyboard focus (`title`, and the element can take focus when it is
    not already a link or a button). A host is cut at its start, so the registrable part stays
    (`HostName`); a path is cut in the middle, so the file name stays.
17. **Several lines, wrapped:** a value in a detail view, a summary, a confirmation or an error.
    `overflow-wrap: anywhere` for a path, a URL, a hash and an id; a host breaks after a dot first
    (`HostName`). An error is never cut: it wraps in full (see [UI copy](ui-copy.md), rule 7).
18. **A list in a box of its own:** ports, repositories, hosts, rules inside a card. At most 6
    rows, then "and 14 more" with a link, or a box with `max-height` that scrolls. The card keeps
    its height class; the page does not get a second scroll bar sideways.
19. **A label the app wrote may wrap to two lines and is never cut.** Leave room for a label 40 %
    longer than the English one.

## Checks

Every page is tested at 1024, 1280, 1920, 2560 and 3440 px (`WIDTHS` in `ui/e2e/widths.ts`), with
the seeded data and with every host, URL, path and name made 120 characters longer
(`lengthenUserStrings`):

- no horizontal page scroll;
- no line of text longer than 90 characters, no field wider than 32rem, no card wider than 32rem
  unless it spans its row, no column wider than its maximum;
- no clipped label: an element that does not declare rule 16 has `scrollWidth <= clientWidth`;
- no moved edge: every card, column and panel has the same left and right edge with the long
  values as with the seeded ones.

`PUDDLE_LAYOUT_SHOTS=<folder> npx playwright test e2e/layout-shots.spec.ts` saves a screenshot of
every page and the main dialogs at each width, with the box sizes as JSON, for a design review.

Not built yet: the four checks as a gate. `e2e/narrow.spec.ts` holds the first one at 390 px only.
