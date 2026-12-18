# UI copy

Rules for every text the app shows: pages, dialogs, notices, the tray and desktop notifications.
The reader is a developer who knows what SSH, a port, a token and a proxy are. Less text is the
default: a screen is read at a glance, and every extra sentence hides the ones that matter.

1. **Every text earns its place now.** Ask of each text on screen: does the reader do or decide something differently because of it, right now, and is that not already clear from the label, the value or the control? If not, delete it. A rare edge case goes behind a small (i) control (`InfoTip`), never in text that is always shown. A consequence of an action goes next to that action (its confirm dialog or its button), not on the status it changes.
2. **Labels are terse.** One to three words, a noun or a verb: "SSH", "Root disk", "Stop". No full stop.
3. **One short line of helper text per control at most**, and only when it passes rule 1: a unit, a default that differs from what the reader expects, a consequence of this control. Most controls need none.
4. **Never restate.** No sentence repeats its label, its heading, a column header or the badge next to it. A heading gets no introduction paragraph.
5. **Don't narrate what the screen shows.** No "Puddle will ...", "This page lists ...", "Here you can ...".
6. **Don't define common terms.** SSH, port forward, access token, CA certificate, environment variable, `.gitconfig`: name them and move on.
7. **Numbers and names over prose.** "4 of 8 GB", "127.0.0.1:2222", "expires in 3 days", the host, the path, the command to copy. Names, never ids, where a name exists.
8. **An error is one line: what failed, why when known, and what to do.** It carries the name, host or status that identifies it. The log holds the rest.
9. **A security consequence, a data loss or a limit is kept in full where the reader acts on it:** the confirm dialog, the switch that opens access, the field whose value is limited. Cut around these, never into them. On a status line or a page intro the same fact fails rule 1.
10. **One verb per action, everywhere:** Create, Delete, Start, Stop, Allow, Deny, Add, Remove, Save, Copy. No "Get started", no exclamation marks, no praise, no "simply", "just" or "please".
11. **An empty state is one line and one action:** what is missing and the button that adds it.
12. **A confirmation names the object and the consequence** in its title and its button: "Delete web-shop", not "Are you sure?" and "OK".
13. **Cutting means deleting.** A removed sentence does not move into a second paragraph. Only a rare edge case moves, and only behind an (i) control (rule 1). A concept that needs more than one line gets a "Docs" link.

Not built: verbosity modes (a setting that shows longer explanations). Until one exists, every text is
written to these rules.

When a text changes, update the e2e spec that asserts it and run `e2e/wrapping.spec.ts`,
`e2e/narrow.spec.ts` (390 px) and the axe scan for its page. A setting's name or description is also
in the search index (`ui/src/lib/settings/pages.ts`, `ui/src/lib/workspaces/settings-search.ts`).
