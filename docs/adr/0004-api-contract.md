# 0004: API contract, OpenAPI-first, not type-only

Date: 2026-08-20

Status: accepted

Amends: [0002](0002-wire-format-and-types.md) and [0003](0003-product-frontend.md), which both named
`ts-rs`. That was the right tool for the problem as stated then: an internal boundary, types only,
added late. With Svelte decided, TypeScript is permanent and the API has more consumers than the UI,
so the problem changed.

## Why the earlier pick no longer fits

`ts-rs` generates payload types. It says nothing about endpoints: the path, the method, the query
parameters, the status codes, or which request type goes with which response type. With it the UI
still hand-writes `fetch('/api/rules/' + id, {method:'POST'})`, and a typo, a renamed route or a
changed method is a 404 at run time in a webview instead of a compile error. For five screens added
later, that was acceptable. For eight to twelve screens, a CLI, browser mode, automation and a
likely extensions API, the endpoints are the contract, and they should be checked.

There should also be one generator per source of truth. Once a spec exists, `ts-rs` would be a
second generator of the same facts.

## Decision

OpenAPI 3.1, generated from the Rust handlers, and used as a typed client in Svelte.

- Server: `utoipa` 5.5 for the schemas and path annotations, wired through `utoipa-axum`'s
  `OpenApiRouter`, which registers each route and its spec entry together so they cannot drift
  apart. The spec is served at `/api/openapi.json`, and `utoipa-scalar` serves an API page to browse
  in dev builds.
- Client: `openapi-typescript` 7.13 for the types and `openapi-fetch` 0.17 (about 6 kB) for the
  client. A wrong path, a wrong method, a missing body field or a misread response is a compile
  error, and the client adds almost no runtime code.
- CI gate: regenerate the spec and the TypeScript types, then run `git diff --exit-code`. Both files
  are committed.
- `ts-rs` is out, so there is one generator.

### The SSE stream is the exception

OpenAPI describes `text/event-stream` badly. So the event union is declared as OpenAPI component
schemas, with the same derives and types, and appears in the same generated `.d.ts`. The transport
is a hand-written typed `EventSource` wrapper of about thirty lines that switches on the ADR 0002
discriminator. The types are generated once, and the wrapper has no schema of its own that could
drift.

### Conventions added to ADR 0002

- No `#[serde(flatten)]` in wire types. Generators mangle the schemas it produces, and it is the
  most common cause of an OpenAPI spec that does not match what the server sends.
- Every request and response body is a named struct, never an anonymous tuple or a bare map, so the
  spec has stable component names and the generated TypeScript has stable type names.
- Inbound request types get `#[serde(deny_unknown_fields)]`, so the server enforces the spec instead
  of only publishing it. That matters once an extension or a script is the caller.

## One thing to check at implementation time

`utoipa` itself is maintained (5.5.0, May 2026, about 13M recent downloads), but `utoipa-axum` is at
0.2.0 from January 2025, which may mean stable or may mean abandoned. Before committing to it, check
that it supports the axum version Puddle pins. If it does not, use `aide` 0.15.1 (April 2026, built
for axum, the same OpenAPI-first shape) and keep the rest of this ADR unchanged. That is a
thirty-minute check against a real `Cargo.toml`.

## Alternatives considered

- `ts-rs` plus a hand-written client. About half a day cheaper, and it gives payload types only.
  Rejected above.
- `specta` 2. It would give types and OpenAPI from one derive, but its latest stable release is
  1.0.5 and the 2.x line has been in pre-release for a long time. It is not a contract-layer
  dependency today.
- `schemars`, then JSON Schema, then TypeScript with runtime validation. That is the answer if the
  client ever has to validate at run time. It does not, because the server is the same binary on the
  same machine. Validation stays on the server through `deny_unknown_fields`.
- `orval` instead of `openapi-fetch`. It generates hooks and heavier clients aimed at React Query,
  more than an app of five to twelve screens with SSE needs.
- protobuf and gRPC. Still no, for the reasons in ADR 0002.

## All options weighed

This table lists every option weighed, including some not written down before. Each was judged
against the same requirements: Rust owns the domain, TypeScript consumes it, a CLI and automation
use the same endpoints, a person must be able to read the audit trail, and an extensions API may
come later.

| Option | Verdict |
|---|---|
| `ts-rs` 12.0.1 | Chosen, then retired. Payload types only, no endpoint checking |
| `typeshare` 1.13.4 | Out. A separately installed CLI, parses source text, the least active of the three |
| `specta` 2 | Out. The latest stable release is 1.0.5, and the 2.x line has been in pre-release for a long time |
| `schemars` 1.2.2, then JSON Schema, then TypeScript | Kept in reserve. The answer if the client ever needs runtime validation, or if a schema file must be published apart from an API spec |
| `utoipa` 5.5, then OpenAPI, then `openapi-typescript` and `openapi-fetch` | Chosen |
| `aide` 0.15.1 | Fallback. The same shape, built for axum, and the pick if `utoipa-axum` does not support the pinned axum |
| `orval` 8.24 | Out. Generates clients shaped for React Query, more than Puddle needs |
| protobuf and gRPC (with Connect, grpc-web, `protobuf-es`) | Out. See ADR 0002: browsers need a shim, binary frames do not fit an SSE text stream, the audit log can no longer be read with `curl` and `grep`, and `protoc` or `buf` comes back into the build |
| Cap'n Proto, FlatBuffers, MessagePack, CBOR | Out for the same reasons, with even less TypeScript tooling. They would only make payloads smaller, which does not matter on loopback |
| GraphQL (`async-graphql` 7.2.1 and graphql-codegen) | The strongest alternative, not written down before. It would cover types, endpoints and the live stream at once: subscriptions could replace SSE, and its TypeScript codegen is good. Out because it is heavy for about 15 endpoints, adds a query planner and its own attack surface (limits on query depth and complexity) to a security tool, and makes the audit harder to inspect: one opaque POST endpoint instead of paths that `grep` finds. Revisit only if several clients with different data needs appear |
| TypeSpec 1.15 (IDL first, emits OpenAPI) | A real interface language for DTOs defined outside both Rust and TypeScript, without protobuf's wire format; not written down before. Out because Puddle owns both ends. Generating from Rust takes less work and cannot drift from the handlers, while an IDL adds a third file to keep in sync. It becomes the right pick when a third party owns the contract |
| Tauri IPC commands with `tauri-specta` 1.0.2 | Typed bindings with no HTTP layer, but the API becomes Tauri-shaped, so browser mode and the CLI no longer share the UI's endpoints. Out on architecture, not tooling: the API is axum on loopback so that these three consumers see one contract |
| Zod first (TypeScript as the source of truth, Rust generated) | Out. It inverts ownership, and the domain lives in Rust |
| Hand-written DTOs, reviewed by people | The baseline the other options improve on. Users find the drift, not CI |

## Consequences

- The API work grows by about a day: annotations on about fifteen endpoints, the codegen wiring and
  the CI gate. That is 1.5 to 2 days of contract work against about 1 day for `ts-rs`.
- The frontend gets type checks on every endpoint. In a UI that mostly makes HTTP calls, endpoint
  mistakes are the bugs most likely to get past review.
- A published, versioned spec exists from the start, so an extensions API or a central policy feed
  needs no retrofit and no protobuf to be well specified.
- ADR 0002's wire conventions are unchanged and now have three more.
