// SPDX-License-Identifier: AGPL-3.0-or-later
import { expect } from "vitest";
import { settle } from "./settle.ts";

type Get = (...args: never[]) => Promise<unknown>;

/**
 * Holds the store's next read open and checks the page does not flash while it
 * waits: the status stays `ready` and what the page shows stays as it was. The
 * store must already be `ready`. `trigger` is whatever makes it read quietly (a
 * live event, a resync, or a save that reads again); a promise it returns is
 * awaited after the read is released. A change of a quiet flag from `true` to
 * `false` at the call site fails here, because the status goes to `loading`
 * while the read is held. `wait` replaces the settle step when the page also has
 * a slow-read notice on a timer.
 */
export async function expectQuietReload(options: {
  api: { GET: unknown };
  status: () => string;
  shown: () => unknown;
  trigger: () => unknown;
  /** Passes the time a slow-read notice needs to show, when the store has one (fake timers). */
  wait?: () => Promise<unknown>;
}): Promise<void> {
  const { api, status, shown, trigger, wait = settle } = options;
  const real = api.GET as Get;
  const before = JSON.stringify(shown());
  expect(status()).toBe("ready");
  let release: () => void = () => {};
  const gate = new Promise<void>((resolve) => (release = resolve));
  let reads = 0;
  api.GET = (async (...args: never[]) => {
    reads += 1;
    await gate;
    return real.apply(api, args);
  }) as Get;
  try {
    const done = Promise.resolve(trigger());
    await wait();
    expect(reads, "the trigger did not start a read").toBeGreaterThan(0);
    expect(status()).toBe("ready");
    expect(JSON.stringify(shown())).toBe(before);
    release();
    await done;
    await settle();
    expect(status()).toBe("ready");
  } finally {
    release();
    api.GET = real;
  }
}
