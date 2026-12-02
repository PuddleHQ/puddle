// SPDX-License-Identifier: AGPL-3.0-or-later
// What a fake answers goes through the wire in the real client, so the store never shares an
// object with the fake. A fake that returned its own live objects let a store that forgot to apply
// an answer still pass. The round trip through JSON is the wire and, unlike `structuredClone`, it
// also copies a Svelte state proxy a component put in a request body. Not shipped (tests import it).
export function copy<T>(value: T): T {
  return value === undefined ? value : (JSON.parse(JSON.stringify(value)) as T);
}
