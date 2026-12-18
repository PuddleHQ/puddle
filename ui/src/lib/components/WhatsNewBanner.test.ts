// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";

import { afterEach, describe, expect, it, vi } from "vitest";
import WhatsNewBanner from "./WhatsNewBanner.svelte";

afterEach(cleanup);

describe("WhatsNewBanner", () => {
  it("names the version and links the release notes on GitHub", async () => {
    const dismiss = vi.fn();
    render(WhatsNewBanner, {
      props: { store: { announced: "0.3.0", dismiss } },
    });
    expect(screen.getByRole("status")).toHaveTextContent(
      "Puddle updated to 0.3.0.",
    );
    const link = screen.getByRole("link", { name: "See what's new" });
    expect(link).toHaveAttribute(
      "href",
      "https://github.com/PuddleHQ/puddle/releases/tag/v0.3.0",
    );
    expect(link).toHaveAttribute("target", "_blank");
    await fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(dismiss).toHaveBeenCalledOnce();
  });

  it("renders nothing without a version to announce", () => {
    render(WhatsNewBanner, {
      props: { store: { announced: null, dismiss: vi.fn() } },
    });
    expect(screen.queryByRole("status")).toBeNull();
  });
});
