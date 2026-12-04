# 0001: Frontend stack, no Angular, server-rendered first

Date: 2026-08-20

Status: accepted; amended by [0003](0003-product-frontend.md). Decision 3 below argued from the
first milestone's shape instead of the product's, and 0003 replaces it with Svelte 5 for the
product. Decision 1, Angular is out, stands. Since 2026-10-06 the code-port list under
"Consequences" no longer holds, because nothing is copied or reimplemented from upstream (ADR 0003's
amendment of that date).

Context: an evaluation of upstream's Angular portal and of the frontend options, made before this
repository existed. The points that decided it are below.

## Decision

1. Angular is out, for the first milestone and for any later SPA. Puddle does not carry over
   upstream's Angular portal and does not port it.
2. The first milestone's frontend is server-rendered from axum. It has five screens (workspaces,
   pending requests, rules, audit, workspace detail), SSE for live updates and a few hundred lines
   of vanilla JS. If the portal needs a terminal, `xterm.js` loads as a plain `<script>`.
3. The SPA question stays open and may never need an answer. If the server-rendered UI is not
   enough, the default is Svelte 5. Dioxus 0.7 is the alternative when one language and a build
   without Node matter more than pre-1.0 churn. The choice is made by building the pending-request
   screen in both, half a day each. React and Leptos are out. React adds nothing over Svelte here,
   and Leptos targets the web first while Puddle is a desktop app.

## Why

- The UI is five screens of tables, buttons and a live list. The hard parts of the product are in
  Rust: the proxy, the policy engine, the sandbox lifecycle and SSH attach.
- Angular adds Node, npm and the Angular CLI to the CI of a repository that builds with `cargo`
  alone, only to render tables.
- The existing Angular components would have saved 1 to 2 days, which does not justify a toolchain.
  Upstream also uses zones while Angular 21 is zoneless by default, so the reactive code has to be
  rewritten whatever the target.
- The event model does not exist yet, so picking a framework now means picking without the facts.
  Rendering on the server postpones the choice for 2 to 3 days of work. Stripping upstream's portal
  would have cost 6 to 9 days and a fresh SPA 5 to 7.

## Consequences

- The code-port list shrinks. Only framework-free files can be copied: `path-allowlist.util.ts`
  (52 LOC), `pie-menu.model.ts` (29), `icons.ts` (45), the logic of the two pipes (about 40) and the
  theme tokens (about 150), roughly 320 LOC in all. The Angular components (`container-terminal`
  301, `pie-menu` 280, `path-allowlist` 156, `confirm-modal` 39, about 780 LOC) are reimplemented
  with the originals as a guide, not copied. The interaction design carries over in full as lessons
  written down from the evaluation.
- The first milestone has no Node in the build. Keep it that way as long as it holds.
- The expected case is that the server-rendered UI is enough and no SPA is ever added.

## Revisit if

A second developer who knows frontend work joins and will own the UI long term, or Puddle has to
ship the same portal to central or server deployments as well as the desktop app. Fleet views then
return and the UI is no longer five screens. Reopening the question then is a new decision with new
facts, not a reversal of this one.
