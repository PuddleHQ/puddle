// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import SshCommand from "./SshCommand.svelte";

afterEach(cleanup);

describe("SshCommand", () => {
  it("shows nothing while direct SSH is off", () => {
    render(SshCommand, {
      props: { workspace: workspace("demo", { direct_ssh: false }) },
    });
    expect(screen.queryByTestId("ssh-command")).toBeNull();
  });

  it("shows the host entry's command and what it needs on a running workspace", () => {
    render(SshCommand, {
      props: {
        workspace: workspace("demo", { direct_ssh: true, status: "running" }),
      },
    });
    expect(screen.getByText("ssh puddle-w-demo")).toBeInTheDocument();
    expect(
      screen.getByText("Needs Puddle running on this computer."),
    ).toBeInTheDocument();
  });

  it("says it opens with the workspace when the workspace is stopped", () => {
    render(SshCommand, {
      props: {
        workspace: workspace("demo", { direct_ssh: true, status: "stopped" }),
      },
    });
    expect(
      screen.getByText("Opens when the workspace starts."),
    ).toBeInTheDocument();
  });

  it("copies the command", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    render(SshCommand, {
      props: { workspace: workspace("demo", { direct_ssh: true }) },
    });
    await fireEvent.click(
      screen.getByRole("button", { name: "Copy ssh command" }),
    );
    expect(writeText).toHaveBeenCalledWith("ssh puddle-w-demo");
    expect(await screen.findByText("Copied")).toBeInTheDocument();
    vi.unstubAllGlobals();
  });

  it("stays Copy when the clipboard refuses", async () => {
    vi.stubGlobal("navigator", {
      clipboard: { writeText: vi.fn().mockRejectedValue(new Error("no")) },
    });
    render(SshCommand, {
      props: { workspace: workspace("demo", { direct_ssh: true }) },
    });
    await fireEvent.click(
      screen.getByRole("button", { name: "Copy ssh command" }),
    );
    expect(screen.getByText("Copy")).toBeInTheDocument();
    vi.unstubAllGlobals();
  });
});
