// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import RootDiskControls from "./RootDiskControls.svelte";

afterEach(cleanup);

describe("RootDiskControls", () => {
  it("says why Make root disk bigger is greyed when the size is not known", () => {
    render(RootDiskControls, {
      props: {
        workspace: workspace("demo", {
          status: "running",
          root_disk_size_mib: null,
        }),
      },
    } as never);
    expect(
      screen.getByRole("button", { name: /Make root disk bigger/ }),
    ).toBeDisabled();
    expect(document.querySelector(".why")?.textContent).toContain(
      "root disk size is not known",
    );
  });
});
