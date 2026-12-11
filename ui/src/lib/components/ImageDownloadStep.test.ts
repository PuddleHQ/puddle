// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ImageDownload } from "#lib/stores/image-download.svelte.ts";
import { stubApi } from "#lib/testing/stub-api.ts";
import ImageDownloadStep from "./ImageDownloadStep.svelte";

afterEach(cleanup);

const body = (over: Record<string, unknown>) => ({
  state: "idle",
  bytes_done: null,
  bytes_total: null,
  reason: null,
  ...over,
});

function mount(first: Record<string, unknown>) {
  const api = {
    GET: vi.fn(async () => ({ data: body(first) })),
    POST: vi.fn(async () => ({
      data: body({ state: "downloading", bytes_done: 0, bytes_total: 100 }),
    })),
    DELETE: vi.fn(async () => ({ data: body({}) })),
  };
  const store = new ImageDownload(stubApi(api), undefined);
  render(ImageDownloadStep, { props: { store } } as never);
  return { api, store };
}

describe("the image download step", () => {
  it("offers one button and starts nothing on its own", async () => {
    const { api } = mount({});
    expect(
      screen.getByRole("button", { name: "Download the workspace image now" }),
    ).toBeInTheDocument();
    expect(api.POST).not.toHaveBeenCalled();
  });

  it("starts the download on the click and then offers Cancel with the bar", async () => {
    const { api } = mount({});
    await fireEvent.click(
      screen.getByRole("button", { name: "Download the workspace image now" }),
    );
    expect(api.POST).toHaveBeenCalledTimes(1);
    expect(await screen.findByRole("status")).toHaveTextContent(
      "Downloading the image",
    );
    expect(screen.getByRole("progressbar")).toHaveValue(0);
    await fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(api.DELETE).toHaveBeenCalledTimes(1);
  });

  it("shows the bytes and the percent of a running download", async () => {
    mount({ state: "downloading", bytes_done: 50, bytes_total: 100 });
    expect(await screen.findByRole("status")).toHaveTextContent("50 %");
    expect(screen.getByRole("progressbar")).toHaveValue(50);
  });

  it("names the unpack phase", async () => {
    mount({ state: "unpacking", bytes_done: 1, bytes_total: null });
    expect(await screen.findByRole("status")).toHaveTextContent(
      "Preparing the image",
    );
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("says the image is there once ready", async () => {
    mount({ state: "ready" });
    expect(await screen.findByRole("status")).toHaveTextContent(
      "The workspace image is downloaded",
    );
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("keeps the button after a failure and says why", async () => {
    mount({ state: "failed", reason: "registry unreachable" });
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "registry unreachable",
    );
    expect(
      screen.getByRole("button", { name: "Download the workspace image now" }),
    ).toBeInTheDocument();
  });

  it("says so under the button when the host cannot be reached", async () => {
    const { api } = mount({});
    api.POST.mockRejectedValueOnce(new Error("down"));
    await fireEvent.click(
      screen.getByRole("button", { name: "Download the workspace image now" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "did not answer",
    );
  });
});
