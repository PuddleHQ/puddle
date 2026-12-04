// SPDX-License-Identifier: AGPL-3.0-or-later
// The licence texts are a lazy chunk; when it cannot be fetched (an old tab after an upgrade removed
// it) the section says so instead of loading forever. Its own file because the failing fetch is
// mocked for every test in it.
import { fireEvent, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";

const { api } = await vi.hoisted(() => import("./settings-harness.ts"));
vi.mock("#lib/api/client.ts", () => ({ api }));
vi.mock("$app/navigation", () => ({ goto: vi.fn() }));
vi.mock("$app/state", () => ({
  page: {
    url: new URL("http://127.0.0.1/settings/this-computer"),
    status: 200,
    error: null,
  },
}));
vi.mock("#lib/settings/notices.ts", () => ({
  noticesText: () =>
    Promise.reject(
      new TypeError("Failed to fetch dynamically imported module"),
    ),
}));

import { installReset, open } from "./settings-setup.ts";

installReset();

describe("third-party licences", () => {
  it("says the texts could not be loaded when their chunk fails, instead of loading forever", async () => {
    await open();
    const summary = screen.getByText("Third-party licences");
    await fireEvent.click(summary);
    expect(
      await screen.findByText("Couldn't load the licence texts."),
    ).toBeInTheDocument();
    expect(screen.queryByText(/Loading/)).toBeNull();
    expect(
      screen.queryByLabelText("Third-party licences", { selector: "pre" }),
    ).toBeNull();
  });
});
