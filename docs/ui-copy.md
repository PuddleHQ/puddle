# UI copy

Rules for every text the app shows: pages, dialogs, notices, the tray and desktop notifications.
The reader is a developer who knows what SSH, a port, a token and a proxy are. Less text is the
default: a screen is read at a glance, and every extra sentence hides the ones that matter.

1. **Labels are terse.** One to three words, a noun or a verb: "SSH", "Root disk", "Stop". No full stop.
2. **One short line of helper text per control at most**, and only when it says what the label cannot: a unit, a default, a consequence. Most controls need none.
3. **Never restate.** No sentence repeats its label, its heading, a column header or the badge next to it. A heading gets no introduction paragraph.
4. **Don't narrate what the screen shows.** No "Puddle will ...", "This page lists ...", "Here you can ...".
5. **Don't define common terms.** SSH, port forward, access token, CA certificate, environment variable, `.gitconfig`: name them and move on.
6. **Numbers and names over prose.** "4 of 8 GB", "127.0.0.1:2222", "expires in 3 days", the host, the path, the command to copy.
7. **An error is one line: what failed, why when known, and what to do.** It carries the name, host or status that identifies it. The log holds the rest.
8. **Keep what the reader needs to act, in full:** a security consequence (what a workspace can now read or send), a data loss (what is deleted and whether it comes back), a limit (a size, a count, a time). Cut around these, never into them.
9. **One verb per action, everywhere:** Create, Delete, Start, Stop, Allow, Deny, Add, Remove, Save, Copy. No "Get started", no exclamation marks, no praise, no "simply", "just" or "please".
10. **An empty state is one line and one action:** what is missing and the button that adds it.
11. **A confirmation names the object and the consequence** in its title and its button: "Delete web-shop", not "Are you sure?" and "OK".
12. **Cutting means deleting.** A removed sentence does not move into a tooltip or a second paragraph. A concept that needs more than one line gets a "Docs" link.

Not built: verbosity modes (a setting that shows longer explanations). Until one exists, every text is
written to these rules.

When a text changes, update the e2e spec that asserts it and run `e2e/wrapping.spec.ts`,
`e2e/narrow.spec.ts` (390 px) and the axe scan for its page. A setting's name or description is also
in the search index (`ui/src/lib/settings/pages.ts`, `ui/src/lib/workspaces/settings-search.ts`).
