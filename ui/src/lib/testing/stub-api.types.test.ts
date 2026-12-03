// SPDX-License-Identifier: AGPL-3.0-or-later
// Compile-time checks, enforced by `svelte-check` like `api/client.types.test.ts`: each
// `@ts-expect-error` must be a type error. The functions are never called.
import { expect, it } from "vitest";
import type { ApiClient } from "#lib/api/client.ts";
import { stubApi } from "./stub-api.ts";

const readsOnly = (_api: Pick<ApiClient, "GET">) => undefined;
const readsAndWrites = (_api: Pick<ApiClient, "GET" | "PUT">) => undefined;

function typeChecks() {
  // Right: the verbs the store takes, with any answer.
  readsOnly(stubApi({ GET: async () => ({ data: { anything: 1 } }) }));
  readsAndWrites(stubApi({ GET: async () => ({}) }));

  // A verb the store does not take.
  // @ts-expect-error the store takes no DELETE
  readsOnly(stubApi({ GET: async () => ({}), DELETE: async () => ({}) }));
  // A misspelt verb.
  // @ts-expect-error `Get` is not a verb
  readsOnly(stubApi({ Get: async () => ({}) }));
  // A verb that is not a function.
  // @ts-expect-error GET must be a function
  readsOnly(stubApi({ GET: { data: 1 } }));
}

it("type checks are compiled by svelte-check, not run", () => {
  expect(typeof typeChecks).toBe("function");
});
