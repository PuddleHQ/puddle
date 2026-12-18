// SPDX-License-Identifier: AGPL-3.0-or-later
// The upload calls against a stand-in service that sees the raw request.
import { beforeEach, describe, expect, it, vi } from "vitest";

const wire = vi.hoisted(() => ({
  seen: [] as { url: string; method: string; type: string | null }[],
  bodies: [] as string[],
  handler: (_request: Request): Promise<Response> =>
    Promise.reject(new Error("no handler")),
}));
vi.mock("#lib/api/client.ts", async () => {
  const real =
    await vi.importActual<typeof import("#lib/api/client.ts")>(
      "#lib/api/client.ts",
    );
  return {
    api: real.createApiClient({
      baseUrl: "http://127.0.0.1:1",
      getToken: () => "tok",
      fetch: async (input) => {
        const request = input as Request;
        wire.seen.push({
          url: request.url,
          method: request.method,
          type: request.headers.get("content-type"),
        });
        wire.bodies.push(await request.clone().text());
        return wire.handler(request);
      },
    }),
  };
});

import { toasts } from "#lib/stores/toasts.svelte.ts";
import { pastedFiles, uploadFile, uploadPasted } from "./upload.ts";

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });

beforeEach(() => {
  wire.seen = [];
  wire.bodies = [];
  wire.handler = () => Promise.reject(new TypeError("down"));
  toasts.items = [];
});

const file = (name: string, text = "hello") => new File([text], name);

describe("uploadFile", () => {
  it("posts the file as it is, under its own name, and returns the path it got", async () => {
    wire.handler = () =>
      Promise.resolve(json({ path: "/workspace/uploads/a (1).txt" }, 201));
    const result = await uploadFile("shop", file("a b.txt"));
    expect(result).toEqual({
      ok: true,
      name: "a b.txt",
      path: "/workspace/uploads/a (1).txt",
    });
    expect(wire.seen[0]).toEqual({
      url: "http://127.0.0.1:1/api/workspaces/shop/uploads/a%20b.txt",
      method: "POST",
      type: "application/octet-stream",
    });
    expect(wire.bodies[0]).toBe("hello");
  });

  it("sends a chosen folder in the query", async () => {
    wire.handler = () => Promise.resolve(json({ path: "/w/x/a" }, 201));
    await uploadFile("shop", file("a"), "/w/x");
    expect(wire.seen[0]?.url).toContain("?folder=%2Fw%2Fx");
  });

  it("returns the service's own reason for a refusal", async () => {
    wire.handler = () =>
      Promise.resolve(
        json(
          { code: "conflict", message: "the workspace is not running" },
          409,
        ),
      );
    expect(await uploadFile("shop", file("a"))).toEqual({
      ok: false,
      name: "a",
      reason: "The workspace is not running.",
    });
  });

  it("says the service is down when nothing answers", async () => {
    const result = await uploadFile("shop", file("a"));
    expect(result).toMatchObject({
      ok: false,
      reason: expect.stringContaining("isn't answering"),
    });
  });
});

describe("pastedFiles", () => {
  it("lists the files of a paste and nothing for a paste of text", () => {
    const a = file("a");
    expect(pastedFiles({ clipboardData: { files: [a] } } as never)).toEqual([
      a,
    ]);
    expect(pastedFiles({ clipboardData: { files: [] } } as never)).toEqual([]);
    expect(pastedFiles({ clipboardData: null } as never)).toEqual([]);
  });
});

describe("uploadPasted", () => {
  it("leaves one toast per file with the path and a button that copies it", async () => {
    let n = 0;
    wire.handler = () =>
      Promise.resolve(json({ path: `/workspace/uploads/f${++n}` }, 201));
    const copy = vi.fn(() => Promise.resolve());
    await uploadPasted("shop", [file("one"), file("two")], copy);
    const messages = toasts.items.map((t) => t.message);
    expect(messages).toEqual([
      "Uploaded one to /workspace/uploads/f1",
      "Uploaded two to /workspace/uploads/f2",
    ]);
    toasts.items[0]?.action?.run();
    expect(copy).toHaveBeenCalledWith("/workspace/uploads/f1");
  });

  it("says why a file was refused and goes on with the next", async () => {
    let n = 0;
    wire.handler = () =>
      Promise.resolve(
        ++n === 1
          ? json(
              { code: "invalid", message: "the file's name is too long" },
              422,
            )
          : json({ path: "/workspace/uploads/ok" }, 201),
      );
    await uploadPasted("shop", [file("bad"), file("ok")], () =>
      Promise.resolve(),
    );
    const [first, second] = toasts.items;
    expect(first).toMatchObject({
      tone: "error",
      message: "Could not upload bad. The file's name is too long.",
    });
    expect(second?.message).toBe("Uploaded ok to /workspace/uploads/ok");
  });

  it("copies through the browser clipboard when none is given", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    wire.handler = () =>
      Promise.resolve(json({ path: "/workspace/uploads/a" }, 201));
    await uploadPasted("shop", [file("a")]);
    toasts.items[0]?.action?.run();
    expect(writeText).toHaveBeenCalledWith("/workspace/uploads/a");
  });

  it("survives a clipboard that refuses the copy", async () => {
    wire.handler = () => Promise.resolve(json({ path: "/p" }, 201));
    await uploadPasted("shop", [file("a")], () =>
      Promise.reject(new Error("no")),
    );
    expect(() => toasts.items[0]?.action?.run()).not.toThrow();
  });
});
