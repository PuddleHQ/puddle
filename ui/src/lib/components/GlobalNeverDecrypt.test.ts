// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = await vi.hoisted(async () => {
  const mod = await import("#lib/testing/fake-learned.ts");
  return new mod.FakeLearnedApi();
});
vi.mock("#lib/api/client.ts", () => ({ api }));

import GlobalNeverDecrypt from "./GlobalNeverDecrypt.svelte";

beforeEach(() => {
  api.globalNames = [];
  api.calls = [];
  api.bodies = [];
  api.down = false;
  api.refuse = null;
});
afterEach(cleanup);

const box = () =>
  screen.findByRole("textbox", {
    name: "Never decrypt, in any workspace",
  }) as Promise<HTMLTextAreaElement>;

describe("the global never-decrypt list", () => {
  it("shows the stored names one per line", async () => {
    api.globalNames = ["bank.example", "*.corp.test"];
    render(GlobalNeverDecrypt);
    expect((await box()).value).toBe("bank.example\n*.corp.test");
  });

  it("saves the typed names and says Saved", async () => {
    render(GlobalNeverDecrypt);
    await fireEvent.input(await box(), {
      target: { value: "bank.example\n*.corp.test" },
    });
    await fireEvent.click(screen.getByRole("button", { name: /Save/ }));
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
    expect(api.globalNames.sort()).toEqual(["*.corp.test", "bank.example"]);
  });

  it("says why a refused save failed", async () => {
    render(GlobalNeverDecrypt);
    await fireEvent.input(await box(), { target: { value: "bank.example" } });
    api.refuse = "That is not a host name";
    await fireEvent.click(screen.getByRole("button", { name: /Save/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "That is not a host name",
    );
    expect(api.globalNames).toEqual([]);
  });

  it("says why the list could not be read, and shows no box", async () => {
    api.down = true;
    render(GlobalNeverDecrypt);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Couldn't read the never-decrypt list.",
    );
    expect(screen.queryByRole("textbox")).toBeNull();
  });
});
