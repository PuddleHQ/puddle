// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it, vi } from "vitest";
import { About } from "./about.svelte.ts";
import { stubApi } from "#lib/testing/stub-api.ts";

describe("About", () => {
  it("keeps the version and commit the host reports", async () => {
    const about = new About(
      stubApi({
        GET: vi.fn(async () => ({
          data: { version: "0.1.0", commit: "0123456ab" },
        })),
      }),
    );
    await about.load();
    expect(about.version).toBe("0.1.0");
    expect(about.commit).toBe("0123456ab");
  });

  it("shows dev for a build that was not stamped", async () => {
    const about = new About(
      stubApi({
        GET: vi.fn(async () => ({ data: { version: "0.0.0", commit: "dev" } })),
      }),
    );
    expect(about.shown).toBeNull();
    await about.load();
    expect(about.shown).toBe("dev");
  });

  it("stays empty when the host does not answer", async () => {
    const about = new About(
      stubApi({
        GET: vi.fn(async () => {
          throw new Error("down");
        }),
      }),
    );
    await about.load();
    expect(about.version).toBeNull();
    expect(about.commit).toBeNull();
  });

  it("stays empty when the reply has no data", async () => {
    const about = new About(
      stubApi({ GET: vi.fn(async () => ({ error: {} })) }),
    );
    await about.load();
    expect(about.version).toBeNull();
  });
});
