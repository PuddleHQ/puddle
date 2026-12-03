// SPDX-License-Identifier: AGPL-3.0-or-later
// A test double for the API client a store takes. openapi-fetch's methods are generic overloads
// over the whole schema, so no hand-written stub is assignable to them and each test used to cast
// the stub `as never`, which switched the check off completely. `stubApi` is the one cast, and it
// keeps two checks: the stub must have every verb the store asks for (the store's `StoreApi` is
// the target type, found from the call site), and each verb must be a function. A store that
// starts calling `POST` while a test stub only has `GET` stops compiling. The answer of a verb
// stays `unknown`: the shape of one answer is the fake's business (`testing/fake-*.ts`). Not
// shipped (tests import it).
import type { ApiClient } from "#lib/api/client.ts";

type Verb = "GET" | "PUT" | "POST" | "DELETE" | "PATCH";

// `any` for the arguments: a stub is called with whatever path and init its store builds, and
// each test narrows them itself.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Handler = (...args: any[]) => unknown;

export function stubApi<K extends Verb>(
  stub: Partial<Record<NoInfer<K>, Handler>>,
): Pick<ApiClient, K> {
  return stub as unknown as Pick<ApiClient, K>;
}
