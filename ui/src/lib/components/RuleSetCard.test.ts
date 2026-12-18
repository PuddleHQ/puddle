// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { builtIn, mine, trackerEntries } from "#lib/testing/fake-rule-sets.ts";
import type { RuleSet, RuleSetEntry } from "#lib/rules/sets.ts";
import RuleSetCard from "./RuleSetCard.svelte";
import { within } from "@testing-library/svelte";
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { workspace as fakeWorkspace } from "#lib/testing/fake-workspaces.ts";

afterEach(() => {
  cleanup();
  workspaces.list = [];
});

function mount(set: RuleSet, known = ["api", "web"], pending = false) {
  const props = {
    set,
    pending,
    workspaces: known,
    onSwitch: vi.fn(),
    onAddEntry: vi.fn(),
    onRename: vi.fn(),
    onDelete: vi.fn(),
    onDeleteEntry: vi.fn(),
  };
  render(RuleSetCard, { props } as never);
  return props;
}

describe("a set's colour", () => {
  it("is a chip on the heading, with the name written out", () => {
    mount(mine(4, { name: "Work", fill: { kind: "solid", color: "#c04f7a" } }));
    const heading = screen.getByRole("heading", { name: "Work" });
    expect(heading.firstElementChild).toHaveStyle("--set-fill: #c04f7a");
    expect(heading).toHaveTextContent("Work");
  });

  it("is the built-in set's own", () => {
    mount(builtIn("github", { name: "GitHub" }));
    expect(
      screen.getByRole("heading", { name: "GitHub" }).firstElementChild,
    ).toHaveStyle("--set-fill: #2f80c9");
  });
});

describe("the switch for every workspace while its save is out", () => {
  it("is disabled, so a second click does nothing", async () => {
    const props = mount(builtIn("github"), ["api", "web"], true);
    const box = screen.getByRole("switch", { name: "On for every workspace" });
    expect(box).toBeDisabled();
    box.click();
    expect(props.onSwitch).not.toHaveBeenCalled();
  });

  it("works as before when nothing is out", () => {
    mount(builtIn("github"));
    expect(
      screen.getByRole("switch", { name: "On for every workspace" }),
    ).toBeEnabled();
  });
});

describe("a built-in set", () => {
  it("says what it is, that it ships off, and has no actions of yours", () => {
    mount(builtIn("github", { name: "GitHub", changed_at: 0 }));
    expect(screen.getByRole("article", { name: "GitHub" })).toBeInTheDocument();
    expect(screen.queryByText("Built in")).toBeNull();
    expect(screen.queryByText("builtin:github")).toBeNull();
    expect(screen.getByText(/Updated by Puddle/)).toBeInTheDocument();
    expect(
      screen.getByRole("switch", { name: "On for every workspace" }),
    ).not.toBeChecked();
    expect(
      screen
        .getByRole("switch", { name: "On for every workspace" })
        .closest(".row")
        ?.querySelector(".muted"),
    ).toHaveTextContent(/^Off$/);
    expect(screen.getByText("1 entry")).toBeInTheDocument();
    expect(screen.getByText("main host")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Edit" })).toBeNull();
    expect(screen.queryByRole("button", { name: /^Delete/ })).toBeNull();
  });

  it("asks the page to switch it, and leaves the box as it was until the answer", async () => {
    const props = mount(builtIn("github"));
    const box = screen.getByRole("switch", { name: "On for every workspace" });
    await fireEvent.click(box);
    expect(props.onSwitch).toHaveBeenCalledWith(props.set, null, true);
    expect(box).not.toBeChecked();
  });

  it("switches for one workspace with a three-way switch that shows where it stands", async () => {
    workspaces.list = [
      { ...fakeWorkspace("Shop"), id: "g07jxx5q" },
      { ...fakeWorkspace("api"), id: "h19kyy6r" },
    ];
    const props = mount(
      builtIn("github", {
        global: true,
        overrides: [{ workspace: "g07jxx5q" as never, enabled: false }],
      }),
      [],
    );
    expect(screen.getByText("Per workspace (1 differs)")).toBeInTheDocument();
    const list = screen.getByRole("list", {
      name: "Switch github per workspace",
    });
    expect(
      within(list)
        .getAllByRole("listitem")
        .map((li) => li.firstElementChild?.textContent),
    ).toEqual(["api", "Shop"]);
    const shop = within(list).getByRole("group", { name: "github in Shop" });
    expect(within(shop).getByRole("button", { name: "Off" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    await fireEvent.click(
      within(shop).getByRole("button", { name: /^Follow/ }),
    );
    expect(props.onSwitch).toHaveBeenCalledWith(props.set, "g07jxx5q", null);
    const api = within(list).getByRole("group", { name: "github in api" });
    expect(
      within(api).getByRole("button", { name: "Follow (on)" }),
    ).toHaveAttribute("aria-pressed", "true");
    await fireEvent.click(within(api).getByRole("button", { name: "Off" }));
    expect(props.onSwitch).toHaveBeenCalledWith(props.set, "h19kyy6r", false);
    await fireEvent.click(
      screen.getByRole("button", { name: "Back to the default (off)" }),
    );
    expect(props.onSwitch).toHaveBeenCalledWith(props.set, null, null);
  });

  it("lists a workspace a switch still names after it is gone, and says when there are none", () => {
    mount(
      builtIn("github", {
        overrides: [{ workspace: "gone1234" as never, enabled: true }],
      }),
    );
    expect(screen.getByText("Per workspace (1 differs)")).toBeInTheDocument();
    cleanup();
    mount(
      builtIn("github", {
        overrides: [
          { workspace: "gone1234" as never, enabled: true },
          { workspace: "gone5678" as never, enabled: false },
        ],
      }),
    );
    expect(screen.getByText("Per workspace (2 differ)")).toBeInTheDocument();
    expect(
      screen.getByRole("group", { name: "github in gone1234" }),
    ).toBeInTheDocument();
    cleanup();
    const props = {
      set: builtIn("github"),
      workspaces: [],
      onSwitch: vi.fn(),
      onAddEntry: vi.fn(),
      onRename: vi.fn(),
      onDelete: vi.fn(),
      onDeleteEntry: vi.fn(),
    };
    render(RuleSetCard, { props } as never);
    expect(screen.getByText("Per workspace")).toBeInTheDocument();
    expect(
      screen.getByText("There are no workspaces yet."),
    ).toBeInTheDocument();
  });
});

describe("a set you made", () => {
  it("has its own actions and entries you can delete", async () => {
    const set = mine(4, {
      name: "Client X",
      description: "their tenant",
      entries: [
        {
          pattern: ".azure.com",
          pattern_kind: "suffix",
          effect: "allow",
          note: "",
          enabled: true,
          rule_id: 9,
          expires_at: null,
          precedence: 5,
        },
      ],
    });
    const props = mount(set);
    expect(screen.queryByText("Yours")).toBeNull();
    expect(screen.getByText("their tenant")).toBeInTheDocument();
    expect(
      screen.getByRole("switch", { name: "On for every workspace" }),
    ).toBeChecked();
    await fireEvent.click(screen.getByRole("button", { name: "Add entry" }));
    await fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    await fireEvent.click(screen.getByRole("button", { name: "Delete set" }));
    await fireEvent.click(
      screen.getByRole("button", { name: "Delete *.azure.com from Client X" }),
    );
    expect(props.onAddEntry).toHaveBeenCalledWith(set);
    expect(props.onRename).toHaveBeenCalledWith(set);
    expect(props.onDelete).toHaveBeenCalledWith(set);
    expect(props.onDeleteEntry).toHaveBeenCalledWith(set, set.entries[0]);
  });

  it("says how to fill an empty set", () => {
    mount(mine(4));
    expect(screen.getByText("0 entries")).toBeInTheDocument();
    expect(
      screen.getByText(/approve a request into this set/),
    ).toBeInTheDocument();
  });
});

describe("what a set does", () => {
  const entry = (pattern: string, effect: "allow" | "deny") => ({
    pattern,
    pattern_kind: "exact" as const,
    effect,
    note: "",
    enabled: true,
    rule_id: null,
    expires_at: null,
    precedence: 0,
  });

  it("says Allows for a set of allows", () => {
    mount(builtIn("github"));
    expect(screen.getByText("Allows")).toBeInTheDocument();
  });

  it("says Blocks for a built-in deny set and gives each entry a Deny label", () => {
    mount(
      builtIn("trackers", {
        entries: [
          entry("a.tracker.example", "deny"),
          entry("b.example", "deny"),
        ],
      }),
    );
    expect(screen.getByText("Blocks")).toBeInTheDocument();
    expect(screen.getAllByText("Deny")).toHaveLength(2);
    expect(screen.queryByText("Allow")).toBeNull();
    expect(screen.queryByRole("button", { name: /^Delete/ })).toBeNull();
  });

  it("says Allows and blocks for a mixed set and labels every entry", () => {
    mount(
      mine(5, {
        entries: [entry("ok.example", "allow"), entry("ads.example", "deny")],
      }),
    );
    expect(screen.getByText("Allows and blocks")).toBeInTheDocument();
    expect(screen.getAllByText("Allow")).toHaveLength(1);
    expect(screen.getAllByText("Deny")).toHaveLength(1);
  });

  it("says nothing about an empty set", () => {
    mount(mine(6));
    expect(screen.queryByText(/^Allows|^Blocks/)).toBeNull();
  });
});

describe("a big built-in set", () => {
  function big(extra: Partial<RuleSet> = {}) {
    return builtIn("trackers", {
      entries: trackerEntries(200),
      entry_count: 450,
      ...extra,
    });
  }

  it("lists the first entries and says how many there are", () => {
    render(RuleSetCard, {
      props: { ...baseProps(), set: big(), loadEntries: vi.fn() },
    } as never);
    expect(screen.getByText("450 entries")).toBeInTheDocument();
    expect(screen.getAllByText(/tracker\.example/)).toHaveLength(200);
    expect(screen.getByText("Showing 200 of 450.")).toBeInTheDocument();
  });

  it("searches and shows only the matches", async () => {
    const loadEntries = vi.fn(async () => ({
      entries: trackerEntries(3),
      total: 3,
    }));
    render(RuleSetCard, {
      props: { ...baseProps(), set: big(), loadEntries },
    } as never);
    await fireEvent.input(screen.getByLabelText("Search entries"), {
      target: { value: "h1" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Search" }));
    await screen.findByText("Showing 3 of 3 matches.");
    expect(loadEntries).toHaveBeenCalledWith(expect.anything(), "h1", 0);
    expect(screen.getAllByText(/tracker\.example/)).toHaveLength(3);
    expect(screen.queryByRole("button", { name: "Show more" })).toBeNull();
  });

  it("says when no entry matches", async () => {
    const loadEntries = vi.fn(async () => ({ entries: [], total: 0 }));
    render(RuleSetCard, {
      props: { ...baseProps(), set: big(), loadEntries },
    } as never);
    await fireEvent.input(screen.getByLabelText("Search entries"), {
      target: { value: "zzz" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Search" }));
    expect(await screen.findByText("No entry matches.")).toBeInTheDocument();
    expect(screen.getByText("Showing 0 of 0 matches.")).toBeInTheDocument();
  });

  it("goes back to the first entries when the search is emptied", async () => {
    const loadEntries = vi.fn(async () => ({
      entries: trackerEntries(3),
      total: 3,
    }));
    render(RuleSetCard, {
      props: { ...baseProps(), set: big(), loadEntries },
    } as never);
    const box = screen.getByLabelText("Search entries");
    await fireEvent.input(box, { target: { value: "h1" } });
    await fireEvent.click(screen.getByRole("button", { name: "Search" }));
    await screen.findByText("Showing 3 of 3 matches.");
    await fireEvent.input(box, { target: { value: " " } });
    await fireEvent.click(screen.getByRole("button", { name: "Search" }));
    await screen.findByText("Showing 200 of 450.");
    expect(loadEntries).toHaveBeenCalledTimes(1);
  });

  it("shows more from where the list ends", async () => {
    const loadEntries = vi.fn(async () => ({
      entries: trackerEntries(250).slice(200),
      total: 450,
    }));
    render(RuleSetCard, {
      props: { ...baseProps(), set: big(), loadEntries },
    } as never);
    await fireEvent.click(screen.getByRole("button", { name: "Show more" }));
    await screen.findByText("Showing 250 of 450 matches.");
    expect(loadEntries).toHaveBeenCalledWith(expect.anything(), "", 200);
  });

  it("keeps the newest search when answers arrive out of order", async () => {
    type Page = { entries: RuleSetEntry[]; total: number };
    const held: Record<string, (v: Page) => void> = {};
    const loadEntries = vi.fn(
      (_set: RuleSet, text: string) =>
        new Promise<Page>((resolve) => {
          held[text] = resolve;
        }),
    );
    render(RuleSetCard, {
      props: { ...baseProps(), set: big(), loadEntries },
    } as never);
    const box = screen.getByLabelText("Search entries");
    const search = screen.getByRole("button", { name: "Search" });
    await fireEvent.input(box, { target: { value: "a" } });
    await fireEvent.click(search);
    await fireEvent.input(box, { target: { value: "b" } });
    await fireEvent.click(search);
    held["b"]!({ entries: trackerEntries(2), total: 2 });
    await screen.findByText("Showing 2 of 2 matches.");
    held["a"]!({ entries: trackerEntries(5), total: 5 });
    await new Promise((r) => setTimeout(r, 0));
    expect(screen.getByText("Showing 2 of 2 matches.")).toBeInTheDocument();
    expect(screen.getAllByText(/tracker\.example/)).toHaveLength(2);
  });

  it("ignores a failed read that a newer search has replaced", async () => {
    type Page = { entries: RuleSetEntry[]; total: number };
    const held: Record<
      string,
      { ok: (v: Page) => void; fail: (e: Error) => void }
    > = {};
    const loadEntries = vi.fn(
      (_set: RuleSet, text: string) =>
        new Promise<Page>((ok, fail) => {
          held[text] = { ok, fail };
        }),
    );
    render(RuleSetCard, {
      props: { ...baseProps(), set: big(), loadEntries },
    } as never);
    const box = screen.getByLabelText("Search entries");
    const search = screen.getByRole("button", { name: "Search" });
    await fireEvent.input(box, { target: { value: "a" } });
    await fireEvent.click(search);
    await fireEvent.input(box, { target: { value: "b" } });
    await fireEvent.click(search);
    held["b"]!.ok({ entries: trackerEntries(2), total: 2 });
    await screen.findByText("Showing 2 of 2 matches.");
    held["a"]!.fail(new Error("down"));
    await new Promise((r) => setTimeout(r, 0));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("asks for a page once when Show more is clicked twice", async () => {
    type Page = { entries: RuleSetEntry[]; total: number };
    let answer: (v: Page) => void = () => {};
    const loadEntries = vi.fn(
      () =>
        new Promise<Page>((resolve) => {
          answer = resolve;
        }),
    );
    render(RuleSetCard, {
      props: { ...baseProps(), set: big(), loadEntries },
    } as never);
    const more = screen.getByRole("button", { name: "Show more" });
    await fireEvent.click(more);
    await fireEvent.click(more);
    expect(loadEntries).toHaveBeenCalledTimes(1);
    expect(more).toBeDisabled();
    answer({ entries: trackerEntries(250).slice(200), total: 450 });
    await screen.findByText("Showing 250 of 450 matches.");
    expect(screen.getAllByText(/tracker\.example/)).toHaveLength(250);
    expect(screen.getByRole("button", { name: "Show more" })).toBeEnabled();
  });

  it("says when the entries can't be read", async () => {
    const loadEntries = vi.fn(async () => {
      throw new Error("down");
    });
    render(RuleSetCard, {
      props: { ...baseProps(), set: big(), loadEntries },
    } as never);
    await fireEvent.click(screen.getByRole("button", { name: "Show more" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Puddle couldn't read the entries.",
    );
  });

  it("has no search on a small set", () => {
    render(RuleSetCard, {
      props: { ...baseProps(), set: builtIn("github"), loadEntries: vi.fn() },
    } as never);
    expect(screen.queryByLabelText("Search entries")).toBeNull();
  });
});

function baseProps() {
  return {
    workspaces: [],
    onSwitch: vi.fn(),
    onAddEntry: vi.fn(),
    onRename: vi.fn(),
    onDelete: vi.fn(),
    onDeleteEntry: vi.fn(),
  };
}
