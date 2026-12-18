// SPDX-License-Identifier: AGPL-3.0-or-later
import { beforeEach, describe, expect, it } from "vitest";
import { FakeSource } from "#lib/testing/fake-inbox.ts";
import { FakeProxySignInQuestions } from "#lib/testing/fake-proxy-sign-in-questions.ts";
import { settle } from "#lib/testing/settle.ts";
import { stubApi } from "#lib/testing/stub-api.ts";
import { live } from "./live.svelte.ts";
import {
  isProxySignInEvent,
  ProxySignInQuestionsStore,
} from "./proxy-sign-in-questions.svelte.ts";

let api: FakeProxySignInQuestions;
let source: FakeSource;
let counts: number[];
const make = () =>
  new ProxySignInQuestionsStore(stubApi(api), source, (n) => counts.push(n));

beforeEach(() => {
  api = new FakeProxySignInQuestions();
  source = new FakeSource();
  counts = [];
});

describe("reading", () => {
  it("tells the app's badge by default", async () => {
    api.waiting = ["a.test", "b.test"];
    await new ProxySignInQuestionsStore(stubApi(api), source).load();
    expect(live.proxyAsks).toBe(2);
    live.setProxyAsks(0);
  });

  it("reads the waiting hosts and the answers and tells the badge how many wait", async () => {
    api.waiting = ["wpad-proxy.test"];
    api.answers = [{ host: "old.test", allow: false, at: 5 }];
    const store = make();
    await store.load();
    expect(store.status).toBe("ready");
    expect(store.waiting).toEqual(["wpad-proxy.test"]);
    expect(store.answers).toEqual([{ host: "old.test", allow: false, at: 5 }]);
    expect(counts).toEqual([1]);
  });

  it("fails the first read with the reason, and keeps the list on a quiet one", async () => {
    const store = make();
    api.down = true;
    await store.load();
    expect(store.status).toBe("failed");
    expect(store.reason).toBe("Puddle's service isn't answering.");
    api.down = false;
    api.nextStatus = 409;
    await store.load();
    expect(store.reason).toBe("Refused.");
    api.waiting = ["a.test"];
    await store.load();
    api.down = true;
    await store.load(true);
    api.down = false;
    api.nextStatus = 500;
    await store.load(true);
    expect(store.status).toBe("ready");
    expect(store.waiting).toEqual(["a.test"]);
  });

  it("never lets a slow answer overwrite a newer one", async () => {
    const store = make();
    const real = api.GET;
    let release: (() => void) | undefined;
    api.GET = async (path: string) => {
      if (release === undefined) {
        await new Promise<void>((resolve) => (release = resolve));
      }
      return real(path);
    };
    const slow = store.load();
    api.waiting = ["new.test"];
    await store.load(true);
    api.waiting = [];
    release?.();
    await slow;
    expect(store.waiting).toEqual(["new.test"]);
  });

  it("reads again on its two events and a resync, and for nothing else", async () => {
    const store = make();
    const stop = store.start();
    await settle();
    expect(api.calls).toHaveLength(1);
    source.emit({ type: "status_changed" });
    source.emit(null);
    await settle();
    expect(api.calls).toHaveLength(1);
    source.emit({ type: "proxy_sign_in_asked", host: "a.test" });
    source.emit({ type: "proxy_sign_in_answers_changed" });
    source.resync();
    await settle();
    expect(api.calls).toHaveLength(4);
    stop();
    source.emit({ type: "proxy_sign_in_asked", host: "a.test" });
    await settle();
    expect(api.calls).toHaveLength(4);
  });

  it("knows its events by type only", () => {
    expect(isProxySignInEvent({ type: "proxy_sign_in_asked" })).toBe(true);
    expect(isProxySignInEvent({ type: "proxy_sign_in_answers_changed" })).toBe(
      true,
    );
    expect(isProxySignInEvent({ type: "proxy_sign_in_failed" })).toBe(false);
    expect(isProxySignInEvent("proxy_sign_in_asked")).toBe(false);
    expect(isProxySignInEvent(null)).toBe(false);
  });
});

describe("answering", () => {
  it("allows, denies and removes, keeping the list the service returns", async () => {
    api.waiting = ["wpad-proxy.test"];
    const store = make();
    await store.load();
    expect(await store.answer("wpad-proxy.test", true)).toEqual({ ok: true });
    expect(store.waiting).toEqual([]);
    expect(store.answers).toEqual([
      { host: "wpad-proxy.test", allow: true, at: api.now },
    ]);
    expect(counts).toEqual([1, 0]);
    await store.answer("wpad-proxy.test", false);
    expect(store.answers[0]?.allow).toBe(false);
    expect(await store.forget("wpad-proxy.test")).toEqual({ ok: true });
    expect(store.answers).toEqual([]);
    expect(api.calls.slice(1)).toEqual([
      "PUT wpad-proxy.test true",
      "PUT wpad-proxy.test false",
      "DELETE wpad-proxy.test",
    ]);
  });

  it("says which host failed and why, and changes nothing", async () => {
    api.waiting = ["wpad-proxy.test"];
    const store = make();
    await store.load();
    api.nextStatus = 409;
    expect(await store.answer("wpad-proxy.test", true)).toEqual({
      ok: false,
      message: "Puddle couldn't keep the answer for wpad-proxy.test. Refused.",
    });
    api.nextStatus = 500;
    expect(await store.forget("wpad-proxy.test")).toEqual({
      ok: false,
      message:
        "Puddle couldn't remove the answer for wpad-proxy.test. Refused.",
    });
    api.down = true;
    expect(await store.answer("wpad-proxy.test", true)).toEqual({
      ok: false,
      message: "Puddle's service isn't answering.",
    });
    expect(store.waiting).toEqual(["wpad-proxy.test"]);
  });
});
