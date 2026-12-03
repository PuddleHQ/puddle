// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  FakeRuleSets,
  builtIn,
  mine,
  trackerEntries,
} from "#lib/testing/fake-rule-sets.ts";
import { RuleSetsStore } from "#lib/stores/rule-sets.svelte.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";
import RuleSetsSection from "./RuleSetsSection.svelte";

let api: FakeRuleSets;
let store: RuleSetsStore;

beforeEach(async () => {
  api = new FakeRuleSets();
  api.sets = [builtIn("github", { name: "GitHub" }), mine(4, { name: "Work" })];
  store = new RuleSetsStore({ api: api as never });
  await store.refresh();
  for (const t of [...toasts.items]) toasts.dismiss(t.id);
});
afterEach(cleanup);

function mount() {
  render(RuleSetsSection, {
    props: {
      store,
      workspaces: [],
      onAddEntry: vi.fn(),
      onDeleteEntry: vi.fn(),
    },
  } as never);
}

const card = (name: string) => screen.getByRole("article", { name });
const lastToast = () => toasts.items.at(-1)?.message;

describe("switching", () => {
  it("puts your sets and the built-in ones under their own sub-headings, and leaves out a heading with nothing under it", () => {
    mount();
    const headings = screen
      .getAllByRole("heading", { level: 3 })
      .map((h) => h.textContent);
    expect(headings.slice(0, 1)).toEqual(["Your sets"]);
    expect(headings).toContain("Built-in sets");
    cleanup();
    api.sets = [builtIn("github", { name: "GitHub" })];
    return store.refresh().then(() => {
      mount();
      expect(screen.queryByRole("heading", { name: "Your sets" })).toBeNull();
      expect(
        screen.getByRole("heading", { name: "Built-in sets" }),
      ).toBeInTheDocument();
    });
  });

  it("turns a set off at once and says how many requests it decided", async () => {
    mount();
    api.closes = [7];
    await fireEvent.click(
      within(card("Work")).getByRole("switch", {
        name: "On for every workspace",
      }),
    );
    await waitFor(() =>
      expect(lastToast()).toBe(
        "Work is off for every workspace; it decided 1 waiting request.",
      ),
    );
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("holds the switch for every workspace while its save is out, then frees it", async () => {
    mount();
    let answer: (v: Awaited<ReturnType<typeof store.switchSet>>) => void = () =>
      undefined;
    const spy = vi.spyOn(store, "switchSet").mockImplementation(
      () =>
        new Promise((resolve) => {
          answer = resolve;
        }),
    );
    const box = within(card("Work")).getByRole("switch", {
      name: "On for every workspace",
    });
    await fireEvent.click(box);
    await waitFor(() => expect(box).toBeDisabled());
    box.click();
    expect(spy).toHaveBeenCalledTimes(1);
    answer({ ok: true, value: 0 } as never);
    await waitFor(() => expect(box).toBeEnabled());
  });

  it("frees the switch after a refused save", async () => {
    mount();
    vi.spyOn(store, "switchSet").mockResolvedValue({
      ok: false,
      message: "no",
    } as never);
    const box = within(card("Work")).getByRole("switch", {
      name: "On for every workspace",
    });
    await fireEvent.click(box);
    await waitFor(() => expect(lastToast()).toBe("no"));
    expect(box).toBeEnabled();
  });

  it("asks before turning one on everywhere, and does nothing on cancel", async () => {
    mount();
    await fireEvent.click(
      within(card("GitHub")).getByRole("switch", {
        name: "On for every workspace",
      }),
    );
    const confirm = await screen.findByRole("alertdialog");
    expect(confirm).toHaveTextContent(
      "GitHub: allow its 1 entry in every workspace",
    );
    await fireEvent.click(
      within(confirm).getByRole("button", { name: "Cancel" }),
    );
    expect(api.calls).not.toContain("PUT /api/rule-sets/{id}/switch");
  });

  it("asks too when a set goes back to a default that is on", async () => {
    store.sets = [mine(4, { name: "Work", global: false })];
    mount();
    await fireEvent.click(
      within(card("Work")).getByRole("button", {
        name: "Back to the default (on)",
      }),
    );
    expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
  });

  it("clears the override when the user confirms going back to a default that is on", async () => {
    store.sets = [mine(4, { name: "Work", global: false })];
    mount();
    await fireEvent.click(
      within(card("Work")).getByRole("button", {
        name: "Back to the default (on)",
      }),
    );
    await fireEvent.click(
      within(await screen.findByRole("alertdialog")).getByRole("button", {
        name: "Turn on everywhere",
      }),
    );
    await waitFor(() =>
      expect(api.bodies.at(-1)).toMatchObject({ enabled: null }),
    );
  });

  it("says a set that only blocks blocks its entries, not that it allows them", async () => {
    store.sets = [
      builtIn("trackers", { name: "Trackers", entries: trackerEntries(2) }),
    ];
    mount();
    await fireEvent.click(
      within(card("Trackers")).getByRole("switch", {
        name: "On for every workspace",
      }),
    );
    const confirm = await screen.findByRole("alertdialog");
    expect(confirm).toHaveTextContent(
      "Trackers: block its 2 entries in every workspace",
    );
  });

  it("shows a refused switch as an error", async () => {
    mount();
    api.refuse = { status: 422, message: "nope" };
    await fireEvent.click(
      within(card("Work")).getByRole("switch", {
        name: "On for every workspace",
      }),
    );
    await waitFor(() => expect(lastToast()).toBe("Nope."));
  });
});

describe("making, renaming and deleting", () => {
  it("makes a set from the dialog, and keeps the dialog open on a refusal", async () => {
    mount();
    await fireEvent.click(screen.getByRole("button", { name: "New rule set" }));
    let dialog = await screen.findByRole("dialog", { name: "New rule set" });
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Make rule set" }),
    );
    expect(within(dialog).getByRole("alert")).toHaveTextContent(
      "Give the rule set a name.",
    );
    api.refuse = { status: 422, message: "another rule set has this name" };
    await fireEvent.input(within(dialog).getByLabelText("Name"), {
      target: { value: "Work" },
    });
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Make rule set" }),
    );
    await waitFor(() =>
      expect(within(dialog).getByRole("alert")).toHaveTextContent(
        "Another rule set has this name.",
      ),
    );
    await fireEvent.input(within(dialog).getByLabelText("Name"), {
      target: { value: "Client X" },
    });
    await fireEvent.input(
      within(dialog).getByLabelText("Description (optional)"),
      { target: { value: "their tenant" } },
    );
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Make rule set" }),
    );
    await waitFor(() => expect(lastToast()).toBe("Made rule set Client X."));
    expect(
      screen.getByRole("article", { name: "Client X" }),
    ).toBeInTheDocument();
    // Edit: the dialog starts from the current name.
    await fireEvent.click(
      within(card("Client X")).getByRole("button", { name: "Edit" }),
    );
    dialog = await screen.findByRole("dialog", { name: "Edit rule set" });
    expect(within(dialog).getByLabelText("Name")).toHaveValue("Client X");
    await fireEvent.input(within(dialog).getByLabelText("Name"), {
      target: { value: "Client Y" },
    });
    await fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(lastToast()).toBe("Saved rule set Client Y."));
  });

  it("sends no colour for a new set that was left to Puddle", async () => {
    mount();
    await fireEvent.click(screen.getByRole("button", { name: "New rule set" }));
    const dialog = await screen.findByRole("dialog", { name: "New rule set" });
    expect(within(dialog).getByText(/Puddle picks a colour/)).toBeVisible();
    await fireEvent.input(within(dialog).getByLabelText("Name"), {
      target: { value: "Plain" },
    });
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Make rule set" }),
    );
    await waitFor(() => expect(lastToast()).toBe("Made rule set Plain."));
    expect(api.bodies.at(-1)).toEqual({ name: "Plain", description: "" });
  });

  it("picks a colour from a swatch or the colour control, previews it and saves it", async () => {
    mount();
    await fireEvent.click(screen.getByRole("button", { name: "New rule set" }));
    const dialog = await screen.findByRole("dialog", { name: "New rule set" });
    await fireEvent.input(within(dialog).getByLabelText("Name"), {
      target: { value: "Client X" },
    });
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "#c04f7a" }),
    );
    expect(
      within(dialog).getByRole("button", { name: "#c04f7a" }),
    ).toHaveAttribute("aria-pressed", "true");
    expect(within(dialog).getByText(/#c04f7a, text contrast/)).toBeVisible();
    // The colour control overrides the swatch, and an upper-case value is stored in lower case.
    await fireEvent.input(within(dialog).getByLabelText("Other"), {
      target: { value: "#0A6A85" },
    });
    expect(
      within(dialog).getByRole("button", { name: "#c04f7a" }),
    ).toHaveAttribute("aria-pressed", "false");
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Make rule set" }),
    );
    await waitFor(() => expect(lastToast()).toBe("Made rule set Client X."));
    expect(api.bodies.at(-1)).toEqual({
      name: "Client X",
      description: "",
      fill: { kind: "solid", color: "#0a6a85" },
    });
    expect(
      screen.getByRole("heading", { name: "Client X" }).firstElementChild,
    ).toHaveStyle("--set-fill: #0a6a85");
  });

  it("starts the editor from the set's colour and saves a new one", async () => {
    api.sets = [
      mine(4, { name: "Work", fill: { kind: "solid", color: "#2ea06e" } }),
    ];
    await store.refresh();
    mount();
    await fireEvent.click(
      within(card("Work")).getByRole("button", { name: "Edit" }),
    );
    const dialog = await screen.findByRole("dialog", { name: "Edit rule set" });
    expect(
      within(dialog).getByRole("button", { name: "#2ea06e" }),
    ).toHaveAttribute("aria-pressed", "true");
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "#7a5bc7" }),
    );
    await fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(lastToast()).toBe("Saved rule set Work."));
    expect(api.bodies.at(-1)).toMatchObject({
      fill: { kind: "solid", color: "#7a5bc7" },
    });
    expect(store.sets[0]?.fill.color).toBe("#7a5bc7");
  });

  it("closes the new rule set dialog on Cancel without making anything", async () => {
    mount();
    await fireEvent.click(screen.getByRole("button", { name: "New rule set" }));
    const dialog = await screen.findByRole("dialog", { name: "New rule set" });
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Cancel" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.calls).not.toContain("POST /api/rule-sets");
  });

  it("deletes a set after asking", async () => {
    mount();
    await fireEvent.click(
      within(card("Work")).getByRole("button", { name: "Delete set" }),
    );
    await fireEvent.click(
      within(await screen.findByRole("alertdialog")).getByRole("button", {
        name: "Cancel",
      }),
    );
    expect(api.calls).not.toContain("DELETE /api/rule-sets/{id}");
    await fireEvent.click(
      within(card("Work")).getByRole("button", { name: "Delete set" }),
    );
    const confirm = await screen.findByRole("alertdialog");
    expect(confirm).toHaveTextContent("Work and its 0 entries");
    await fireEvent.click(
      within(confirm).getByRole("button", { name: "Delete rule set" }),
    );
    await waitFor(() => expect(lastToast()).toBe("Deleted rule set Work."));
    expect(screen.queryByRole("article", { name: "Work" })).toBeNull();
  });
});

describe("loading", () => {
  it("says when it is loading or can't read the sets", async () => {
    const fresh = new RuleSetsStore({ api: api as never });
    render(RuleSetsSection, {
      props: {
        store: fresh,
        workspaces: [],
        onAddEntry: vi.fn(),
        onDeleteEntry: vi.fn(),
      },
    } as never);
    expect(screen.getByText(/Loading rule sets/)).toBeInTheDocument();
    fresh.loadError = "Disk is full.";
    fresh.status = "failed";
    expect(
      await screen.findByText(/Couldn't read the rule sets\. Disk is full\./),
    ).toBeInTheDocument();
    fresh.status = "ready";
    expect(
      await screen.findByText(/Couldn't refresh the rule sets/),
    ).toBeInTheDocument();
  });
});

describe("a big built-in set", () => {
  it("reads more entries through the store, and says when that fails", async () => {
    api.full["builtin:trackers"] = trackerEntries(450);
    api.sets = [
      builtIn("trackers", {
        name: "Trackers",
        entries: trackerEntries(200),
        entry_count: 450,
      }),
    ];
    await store.refresh();
    mount();
    await fireEvent.click(screen.getByRole("button", { name: "Show more" }));
    await screen.findByText("Showing 400 of 450 matches.");
    api.refuse = { status: 422, message: "gone" };
    await fireEvent.click(screen.getByRole("button", { name: "Show more" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Puddle couldn't read the entries.",
    );
  });
});
