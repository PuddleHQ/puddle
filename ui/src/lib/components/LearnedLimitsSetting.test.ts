// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = await vi.hoisted(async () => {
  const mod = await import("#lib/testing/fake-learned.ts");
  return new mod.FakeLearnedApi();
});
vi.mock("#lib/api/client.ts", () => ({ api }));

import LearnedLimitsSetting from "./LearnedLimitsSetting.svelte";

beforeEach(() => {
  api.limits = { ttl_secs: 43_200, cap: 1024 };
  api.calls = [];
  api.bodies = [];
  api.down = false;
  api.refuse = null;
});
afterEach(cleanup);

const minutes = () =>
  screen.findByLabelText(
    "Leave a host alone for (minutes)",
  ) as Promise<HTMLInputElement>;
const cap = () =>
  screen.getByLabelText("Hosts remembered per workspace") as HTMLInputElement;
const save = () => screen.queryByRole("button", { name: /Save limits/ });

describe("the learned limits setting", () => {
  it("shows the stored limits in minutes and hosts, with nothing to save yet", async () => {
    render(LearnedLimitsSetting);
    expect(await minutes()).toHaveValue(720);
    expect(cap()).toHaveValue(1024);
    expect(save()).toBeNull();
  });

  it("offers Save after a change, sends seconds, and says Saved", async () => {
    render(LearnedLimitsSetting);
    await fireEvent.input(await minutes(), { target: { value: "30" } });
    await fireEvent.click(save()!);
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
    expect(api.bodies).toEqual([{ ttl_secs: 1800, cap: 1024 }]);
    expect(save()).toBeNull();
  });

  it("sends a changed host count as well", async () => {
    render(LearnedLimitsSetting);
    await minutes();
    await fireEvent.input(cap(), { target: { value: "50" } });
    await fireEvent.click(save()!);
    await screen.findByText("Saved.");
    expect(api.bodies).toEqual([{ ttl_secs: 43_200, cap: 50 }]);
  });

  it("clears Saved when the user types again", async () => {
    render(LearnedLimitsSetting);
    await fireEvent.input(await minutes(), { target: { value: "30" } });
    await fireEvent.click(save()!);
    await screen.findByText("Saved.");
    await fireEvent.input(cap(), { target: { value: "10" } });
    expect(screen.queryByText("Saved.")).toBeNull();
  });

  it("says why a refused save failed and keeps the typed value", async () => {
    render(LearnedLimitsSetting);
    await fireEvent.input(await minutes(), { target: { value: "30" } });
    api.refuse = "Minutes are out of range";
    await fireEvent.click(save()!);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Minutes are out of range.",
    );
    expect(await minutes()).toHaveValue(30);
    expect(screen.queryByText("Saved.")).toBeNull();
  });

  it("says why the limits could not be read, and shows no boxes", async () => {
    api.down = true;
    render(LearnedLimitsSetting);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Couldn't read the limits for hosts left alone.",
    );
    expect(screen.getByRole("alert")).toHaveTextContent("isn't answering");
    expect(screen.queryByRole("spinbutton")).toBeNull();
  });
});
