# 0002: Wire format and type generation

Date: 2026-08-20

Status: accepted; amended by [0003](0003-product-frontend.md) and [0004](0004-api-contract.md). The
wire conventions below stand, and 0004 adds three more. 0003 found that "no type tooling needed"
described only the first milestone's prototype UI. The product has a TypeScript consumer, so 0003
put `ts-rs` in from the start, and 0004 then replaced `ts-rs` with an OpenAPI-first contract.

Context: [ADR 0001](0001-frontend-stack.md), and a comparison of Svelte and Dioxus made before this
repository existed. The comparison asked whether a schema can cancel Dioxus's advantage of sharing
structs between server and UI.

## Decision

Types come from `ts-rs` (v12.0.1, updated 2026-01-31, about 4.6M recent downloads), added on the day
a JavaScript client exists and not before. Rust stays the single source of truth. The generated
`.ts` files are checked in, and CI fails if regenerating them changes them.

No protobuf and no gRPC. Puddle uses JSON over HTTP and SSE.

The wire conventions below apply from the first milestone, before any codegen tool is installed.
The SSE and audit formats are designed this month, the conventions are the part that is expensive
to change later, and the JSONL audit of the proof of concept already follows most of them.

### When is a type generator needed at all?

Tauri does not imply TypeScript. What decides it is who parses the payload, not whether the app
runs in a desktop window:

| UI approach | Cross-language boundary? | Type tooling |
|---|---|---|
| Server-rendered HTML from axum (the first milestone, in a Tauri webview) | No. Rust builds the HTML from Rust structs, and the webview only displays it | None. There is nothing to generate |
| Server-rendered, plus a JSON endpoint that vanilla JS reads | Yes, but informal and small | Optional. At this size, hand-written and reviewed types are enough |
| Svelte SPA | Yes. TypeScript parses JSON | `ts-rs` |
| Dioxus SPA | No. The same Rust structs render the UI | None |

So the desktop app needs no type generation because it is a desktop app. It needs it only if a
TypeScript consumer appears, which under ADR 0001 is a later, deliberate choice.

The JSON conventions are fixed now because the UI is not the only consumer. Two others exist from
the start:

- The audit log. The proof of concept already writes JSON lines, and operators, scripts and later
  exports read them. That makes it a public contract whether or not a frontend reads it.
- The REST endpoints. A CLI, automation and browser mode all use them, and they outlive any one UI.

This shows one choice for the first milestone. The SSE stream carries HTML fragments for lists and
rows, not JSON. The client then needs no schema, no parsing and no types, so "no type tooling" is
true. JSON stays for the audit log and the REST responses, where a script reads the data, not a
webview.

### Wire conventions

| Rule | Why |
|---|---|
| `snake_case` field names, no `rename_all` | Matches Rust and the audit lines the proof of concept already writes (`bytes_up`, `bytes_down`, `ts`). With no transform, a rename cannot break a consumer without anyone seeing it |
| The event stream is one internally tagged enum: `#[serde(tag = "type", rename_all = "snake_case")]` | TypeScript gets a discriminated union whose cases the compiler checks, so `switch (e.type)` covers every event |
| Unit enums serialise as `snake_case` strings (`allow`, `deny`, `requested`) | The audit log stays readable without a table of integer meanings |
| Never `#[serde(untagged)]` | It misparses without an error: a payload lands in the wrong variant |
| Timestamps are epoch milliseconds as `u64`, field `ts` | About 1.7 × 10¹² is far below the 2^53 limit of JavaScript numbers, so no precision is lost, and the values sort and subtract directly. RFC 3339 only where a person reads the value directly |
| IDs: `i64` row ids are fine; anything opaque is a `String` | Row ids stay well under 2^53. UUIDs, tokens and sandbox ids are strings, so nothing can turn them into numbers |
| Always serialise `null`; no `skip_serializing_if` | TypeScript sees `T \| null` every time instead of a field that is sometimes absent and sometimes null. An absent field means only that this version does not have it |
| Only additive changes on the event stream; new fields get `#[serde(default)]` | An old UI in a webview that has not reloaded must not break on a new field |
| Wire types live in one `wire` module | The contract is written on purpose, not copied from whatever the domain structs look like that week |

Start with one set of types where domain and wire agree. Split a wire type out as soon as sharing it
would leak internals or force a domain change for display. Splitting everywhere from the start adds
mapping code that five screens do not need.

### Pipeline, when it arrives

`#[derive(TS)]` and `#[ts(export)]` on the `wire` module export the types into the frontend's source
tree, and the output is committed. A `cargo xtask codegen` wrapper runs the export. CI runs it and
then `git diff --exit-code`, so drift fails the build instead of showing up as `undefined` at run
time.

## Alternatives considered

- `specta`. `specta_openapi` could emit OpenAPI from the same types, but the latest stable release
  is 1.0.5, and the 2.x line has been in pre-release for a long time. It is not a dependency to pick
  for a contract layer now.
- `typeshare`. It needs a separately installed CLI, parses the source text instead of using the type
  system, and is less active (1.13.4, Dec 2025) than ts-rs.
- `schemars` (1.2.2, widely used), then JSON Schema, then TypeScript. It adds a step for the
  internal boundary. It is the right pick if Puddle ever needs runtime validation or a published
  schema file, and it works with the conventions above.
- `utoipa` (5.5.0), then OpenAPI, then `openapi-typescript`. This is the answer for an external,
  documented API used by extensions, a central policy feed or third-party clients. Puddle's own UI
  does not need it.
- protobuf and gRPC, rejected in the Svelte and Dioxus comparison. Browsers need Connect or
  grpc-web, and binary frames do not fit an SSE text stream. A security tool would lose an audit log
  that `curl` and `grep` can read. It brings `protoc` or `buf` back into a build that was just kept
  free of Node, and proto3 has its own problems: integer enums, no required fields, and `int64` as a
  string in protobuf JSON anyway.

## Consequences

- The first milestone installs nothing. The server-rendered UI has no DTO layer, and the SSE stream
  carries HTML fragments, so the client needs no schema.
- The conventions apply at once to the audit rows, the SSE events and the REST responses, so the
  first JavaScript client needs a codegen step, not a redesign.
- If Puddle ever picks Dioxus instead of Svelte, this ADR costs nothing. The `wire` module is
  already the shared set of types, and the codegen step is never added.
