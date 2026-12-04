# 0003: Product frontend, Svelte 5, decided on the product's requirements

Date: 2026-08-20

Status: accepted; amended by [0004](0004-api-contract.md). The Svelte decision stands, but the
contract tool is OpenAPI-first (utoipa, then openapi-typescript and openapi-fetch), not `ts-rs`.

Amended 2026-10-05: decision 3 ("the first milestone gets no UI at all") no longer holds, because
the first milestone now includes the product UI. See
[the amendment](#amendment-2026-10-05-the-first-milestone-includes-the-product-ui) at the end. The
sections above it stand as written on 2026-08-20.

Amended 2026-10-06: no upstream code is copied or reimplemented. The roughly 320 copied and 780
reimplemented LOC under "Consequences" are dropped, and the nine lessons stand. See
[the amendment](#amendment-2026-10-06-written-fresh-no-huddle-material).

Amends: [0001](0001-frontend-stack.md) (the part that defers the SPA question) and
[0002](0002-wire-format-and-types.md) (the reading that no type tooling is needed).

## The correction that produced this ADR

ADRs 0001 and 0002 argued from the first milestone: five screens, rendered on the server, so no
framework and no type generation. That reasoning runs the wrong way. The first milestone is a
prototype that tests the plumbing: the microVM lifecycle, the vsock chokepoint, policy enforcement
and SSH attach. It is not a small version of the product and sets no precedent. Decisions about
the shipped application have to start from that application's requirements.

The rule from now on: a claim in a design document that depends on the first milestone's shape is a
prototype detail, not a design decision.

## What the product's frontend has to carry

The list starts from upstream's real screens, removes what the runtime boundary makes unnecessary
and adds what this architecture needs:

- Workspaces: a list, and a detail page with tabs per workspace; create, start and stop; attach in
  one click, which is the action users take most often.
- Approvals: a pending inbox with four outcomes (allow or deny, for this workspace or for every
  workspace), plus allowing one exact path once path rules exist. It updates live, and it must reach
  the user when no one is looking at that page.
- Firewall: global and per-workspace rules, permanent and time-bound, with subpaths in path mode.
  These are tables with filtering, editing and expiry.
- Audit and network log: a long, growing stream that users filter and search. Users judge whether
  they can trust the product from this log, so it needs real table behaviour, not a `<pre>` block.
- Terminal: xterm, one per workspace.
- Settings: bind mounts (upstream's folder mappings), images, the runtime pin and the theme.
- Snapshots and extensions: later, but they are screens of their own.

That is eight to twelve screens with live data, filters, forms, modals and a design language, an
application that will be maintained for years. Server-rendered HTML with some vanilla JS is the
wrong tool for it. "We might never need an SPA" came from measuring the prototype instead of the
product.

## Decision

1. The product frontend is a Svelte 5 SPA, served by axum (and by Tauri in the desktop shell). At
   product scale every reason for Svelte gets stronger: ready-made components, a real testing path,
   a fast dev loop and no pre-1.0 churn in the code changed every day. Dioxus's advantages (one
   language, no Node, shared structs) stay the same size or shrink, because a generated contract
   closes the type gap for a day or two of setup ([ADR 0004](0004-api-contract.md)).
2. A generated contract is in from the start, with the wire conventions of ADR 0002, the generated
   output committed and a CI diff gate. It is not deferred, because there is now by definition a
   TypeScript consumer. [ADR 0004](0004-api-contract.md) picks the tool: OpenAPI-first instead of
   `ts-rs`, because the endpoints need checking too, not only the payload shapes.
3. The first milestone gets no UI at all. Approve and deny are tested with `puddle approve <id>` and
   `puddle deny <id>` on the CLI, plus the JSONL audit stream. That matches what the prototype is
   for, removes 2 to 3 days of throwaway UI, and stops prototype scaffolding from becoming the
   product's frontend by default.
4. Dioxus stays on record as the option not taken, with its trigger. If the product ever has to
   build without a Node toolchain, in an air-gapped or vendor-restricted build environment, that is
   the reason to revisit it. Developer preference is not.

## Consequences

- The effort moves and grows. The first milestone's frontend shrinks to a CLI subcommand. The
  product frontend becomes its own piece of work after it, sized for eight to twelve screens done
  properly, and reuses the roughly 320 LOC of copied material and the nine interaction lessons.
  Estimates made for the prototype's five screens do not apply to the product.
- Node and Vite return to the build, for the frontend only. The Rust binary still builds with
  `cargo`, and CI gains a frontend job.
- ADR 0002's conventions apply unchanged. Its "no tooling needed" table now describes only the
  prototype.
- The design work already done stands. Nothing of upstream's portal becomes worth carrying, and the
  port list (about 320 LOC copied, about 780 reimplemented, nine lessons) does not depend on which
  framework renders it.

## Amendment 2026-10-05: the first milestone includes the product UI

The first milestone is not done, and nobody else drives it, until it is usable to some degree, not
only a CLI over working plumbing. So it now includes:

- the product UI (this ADR's Svelte 5 SPA), with environment variables whose secrets stay with the
  proxy, a shell-init editor and a ports panel with pinned forwards;
- the Tauri shell, with an MSI installer and code signing;
- browser VS Code in a Tauri window that Puddle owns;
- a message that says "SSH not supported yet, use HTTPS" for git remotes over SSH.

What changes here:

- Decision 3 is superseded. The first milestone has a UI, and it is the product's own frontend.
  Decision 1 (a Svelte 5 SPA, served by axum and by Tauri) and decision 2 (a generated contract,
  ADR 0004) apply to it unchanged. The CLI `approve` and `deny` and the JSONL audit stream stay, as a
  second consumer and for scripted tests.
- "The first milestone is a prototype that sets no precedent" no longer holds. The milestone is the
  first usable cut of the product, built in the product's architecture. The rule of this ADR still
  holds and now matters more: design claims start from the shipped application's requirements,
  never from what was quickest to get running. The build order keeps a CLI-driven plumbing stage
  first, but that stage is not the milestone.
- Decision 3 guarded against prototype scaffolding becoming the product frontend by default. Puddle
  now handles that risk by building no scaffolding UI at all: no server-rendered or throwaway
  screens at any stage.
- The product frontend, and the backend for its first screens, move from after the first milestone
  into it.

Unchanged: decision 4 (Dioxus as the option not taken, with its trigger) and the screen list above.
Snapshots and extensions still come later, after v1 and only if users ask for them.

## Amendment 2026-10-06: written fresh, no Huddle material

Puddle is a personal project of its author, licensed AGPL-3.0-or-later. It takes only ideas from
Huddle and copies no Huddle code. Copyright law counts a translation of code as a modification, so
a Svelte reimplementation written with the Angular original open beside it would still derive from
Huddle.

What changes here:

- The port list is dropped. Puddle does not use the roughly 320 LOC of "copied material"
  (path-allowlist util, pie-menu model, icons, two pipes, theme tokens) or the roughly 780 LOC of
  "reimplemented" components (`container-terminal`, `pie-menu`, `path-allowlist`, `confirm-modal`).
  It uses its own theme tokens, an MIT or ISC icon set such as Lucide and `Intl`-based formatting,
  and builds the pie menu and the confirm modal from the interaction lessons. The logo is Puddle's
  own.
- Clean-room rule: whoever builds these screens, a person or an agent, does not open upstream's
  Angular components, CSS or icon files for them. The same holds for the firewall rules engine and
  its store. They are built from Puddle's own [rules spec](../spec/rules.md) and tests, not from
  upstream's rules, database or test code.
- The nine interaction lessons stand. They are ideas, written in Puddle's own words.
- Writing these pieces fresh costs a few more days than porting would have.
