// SPDX-License-Identifier: AGPL-3.0-or-later
// The create form with a list of repositories, on the fixture backend (scenario `lived-in`): rows
// added and removed by keyboard, a directory clash flagged before the submit, the progress line
// naming each clone, and the notice for a clone that failed while the create still finished.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { APIRequestContext, Locator, Page } from "@playwright/test";
import { type Backend, expect, test } from "./fixture";
import { slowdown } from "./cpu-throttle.ts";
import {
  axeStops,
  boxSide,
  expectNoAxeViolations,
  insideBy,
  watchCsp,
  staysEmpty,
  staysEqual,
} from "./support";

const auth = (backend: Backend) => ({
  Authorization: `Bearer ${backend.token}`,
});

interface Made {
  name: string;
  start_folder: string | null;
  repositories: { entry: string; url: string; directory: string }[];
}

/** The list without its generated entry ids, after checking each has one and no two share it. */
function listed(made: Made): { url: string; directory: string }[] {
  const ids = made.repositories.map((r) => r.entry);
  expect(new Set(ids).size).toBe(ids.length);
  for (const id of ids) expect(id).toMatch(/^[0-9a-hjkmnp-tv-z]{8}$/);
  return made.repositories.map(({ url, directory }) => ({ url, directory }));
}

async function workspace(
  request: APIRequestContext,
  backend: Backend,
  name: string,
): Promise<Made> {
  const response = await request.get(`/api/workspaces/${name}`, {
    headers: auth(backend),
  });
  return (await response.json()) as Made;
}

/** The names of every workspace the service lists. */
async function workspaceNames(
  request: APIRequestContext,
  backend: Backend,
): Promise<string[]> {
  const response = await request.get("/api/workspaces", {
    headers: auth(backend),
  });
  expect(response.ok()).toBe(true);
  return (
    (await response.json()) as { workspaces: { name: string }[] }
  ).workspaces.map((w) => w.name);
}

/** What a read of the service shows beyond `known`: it must stay empty after a refused create. */
const madeBeyond =
  (request: APIRequestContext, backend: Backend, known: string[]) => async () =>
    (await workspaceNames(request, backend)).filter((n) => !known.includes(n));

test.beforeEach(async ({ backend }) => {
  await backend.control.reset("lived-in");
});

async function openList(page: Page, backend: Backend) {
  await backend.installClock(page);
  await backend.signIn(page);
  await page.goto("/workspaces");
  await expect(
    page.getByRole("heading", { level: 1, name: "Workspaces" }),
  ).toBeVisible();
}

const card = (page: Page, name: string): Locator =>
  page.getByRole("article", { name, exact: true });
const dialogOf = (page: Page): Locator =>
  page.getByRole("region", { name: "New workspace" });
const searchOf = (page: Page): Locator =>
  dialogOf(page).getByLabel("Search or paste a URL");
/** The table line of repository `n`: its name, directory, identity, push and Remove. */
const lineOf = (page: Page, n: number): Locator =>
  dialogOf(page)
    .getByTestId("repo-row")
    .nth(n - 1);
/** What the table says under line `n`: its errors and warnings. */
const noteOf = (page: Page, n: number): Locator =>
  lineOf(page, n).locator("xpath=following-sibling::tr[1]");
const dirOf = (page: Page, n: number): Locator =>
  lineOf(page, n).getByLabel(/^Directory of /);
/** Types an address into the search field and presses Enter: the repository joins the table. */
const addAddr = async (page: Page, value: string) => {
  await searchOf(page).fill(value);
  await searchOf(page).press("Enter");
};
/** Opens the folded Options. */
const openOptions = async (page: Page) => {
  const details = dialogOf(page).locator("details");
  if ((await details.getAttribute("open")) === null)
    await details.locator("summary").click();
};

async function openCreate(page: Page): Promise<Locator> {
  await page.getByRole("button", { name: "New workspace" }).first().click();
  await expect(dialogOf(page)).toBeVisible();
  return dialogOf(page);
}

const API = "https://github.com/acme/api.git";
const WEB = "https://github.com/acme/web.git";
const CLI = "https://github.com/acme/cli.git";
const DOCS = "https://gitlab.com/acme/docs.git";

test.describe("the list of repositories", () => {
  test("keyboard only: three repositories added by typing, one removed and focus following", async ({
    page,
    request,
    backend,
  }) => {
    await openList(page, backend);
    await backend.control.step({ do: "hold_workspaces" });
    await page.getByRole("button", { name: "New workspace" }).first().focus();
    await page.keyboard.press("Enter");
    // The search field has the focus on opening: type an address and Enter adds it, and the
    // field stays focused for the next one.
    await expect(searchOf(page)).toBeFocused();
    for (const url of [API, WEB, CLI]) {
      await page.keyboard.type(url);
      await page.keyboard.press("Enter");
      await expect(searchOf(page)).toHaveValue("");
    }
    await expect(dialogOf(page).getByTestId("repo-row")).toHaveCount(3);
    await dirOf(page, 3).fill("cli-tool");

    // Remove the middle row: focus moves to the next row's Remove button, which is row 2 now.
    await dialogOf(page)
      .getByRole("button", { name: "Remove repository 2" })
      .focus();
    await page.keyboard.press("Enter");
    await expect(dialogOf(page).getByTestId("repo-row")).toHaveCount(2);
    await expect(
      dialogOf(page).getByRole("button", { name: "Remove repository 2" }),
    ).toBeFocused();
    await expect(lineOf(page, 2)).toContainText("acme/cli");

    // And one more, so the list has three again.
    await searchOf(page).focus();
    await page.keyboard.type(DOCS);
    await page.keyboard.press("Enter");
    await expect(dialogOf(page).getByLabel("Name")).toHaveValue("api");
    await page.keyboard.press("Control+Enter");
    await expect(dialogOf(page)).toHaveCount(0);

    const created = card(page, "api");
    await expect(created).toContainText("Creating");
    await expect(created).toContainText("acme/api and 2 more");
    // The service names each clone as it goes.
    for (const [n, dir] of [
      [1, "api"],
      [2, "cli-tool"],
      [3, "docs"],
    ] as const) {
      await backend.control.emit({
        type: "workspace_progress",
        workspace: "api",
        step: "cloning",
        detail: [API, CLI, DOCS][n - 1],
        repository: dir,
      });
      await expect(created.getByRole("status")).toContainText(
        `Cloning ${dir}, ${n} of 3`,
      );
    }
    await backend.control.step({ do: "release_workspaces" });
    // The service ends a create running, like the real one.
    await expect(created).toContainText("Running");
    const made = await workspace(request, backend, "api");
    expect(listed(made)).toEqual([
      { url: API, directory: "api" },
      { url: CLI, directory: "cli-tool" },
      { url: DOCS, directory: "docs" },
    ]);
  });

  test("two repositories are two table lines, edited in place, and Create sends both", async ({
    page,
    request,
    backend,
  }) => {
    await openList(page, backend);
    const dialog = await openCreate(page);
    await addAddr(page, API);
    await addAddr(page, WEB);
    await expect(lineOf(page, 1)).toContainText("acme/api");
    await expect(lineOf(page, 1)).toContainText("push");
    await expect(lineOf(page, 2)).toContainText("acme/web");
    await dirOf(page, 1).fill("backend");
    await expect(dirOf(page, 1)).toHaveValue("backend");

    await dialog.getByRole("button", { name: "Create workspace" }).click();
    await expect(dialog).toHaveCount(0);
    await expect
      .poll(async () => listed(await workspace(request, backend, "api")))
      .toEqual([
        { url: API, directory: "backend" },
        { url: WEB, directory: "web" },
      ]);
  });

  test("an Azure DevOps address with the organisation as user name is accepted and stored without it", async ({
    page,
    request,
    backend,
  }) => {
    await openList(page, backend);
    const dialog = await openCreate(page);
    await addAddr(page, "https://acme@dev.azure.com/acme/shop/_git/shop-api");
    await dialog.getByLabel("Name").fill("shop");
    await expect(dialog.getByRole("alert")).toHaveCount(0);
    await dialog.getByRole("button", { name: "Create workspace" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(card(page, "shop")).toBeVisible();
    await expect
      .poll(async () => listed(await workspace(request, backend, "shop")))
      .toEqual([
        {
          url: "https://dev.azure.com/acme/shop/_git/shop-api",
          directory: "shop-api",
        },
      ]);
  });

  test("a password or token in the address is still refused, and the message names no secret", async ({
    page,
    request,
    backend,
  }) => {
    await openList(page, backend);
    const known = await workspaceNames(request, backend);
    const dialog = await openCreate(page);
    const refusal =
      "Remove the user name and password from the URL; Puddle supplies credentials itself.";
    for (const url of [
      "https://acme:s3cret-pat@dev.azure.com/acme/shop/_git/shop-api",
      "https://token@example.com/acme/shop.git",
    ]) {
      await searchOf(page).fill(url);
      await searchOf(page).press("Enter");
      await expect(dialog.getByRole("alert")).toHaveText(refusal);
      await expect(dialog.getByTestId("repo-row")).toHaveCount(0);
      await expect(dialog).not.toContainText("s3cret-pat");
    }
    await staysEmpty(page, madeBeyond(request, backend, known));
  });

  test("the search field reads owner/repo and a missing scheme, offers it as a line, and refuses a credential as it is typed", async ({
    page,
    request,
    backend,
  }) => {
    await openList(page, backend);
    const dialog = await openCreate(page);
    const search = searchOf(page);
    await search.fill("user:pw@github.com/acme/web");
    await expect(dialog.getByRole("alert")).toHaveText(
      "Remove the user name and password from the URL; Puddle supplies credentials itself.",
    );
    await expect(search).toHaveAttribute("aria-invalid", "true");

    await search.fill("acme/web");
    await expect(dialog.getByRole("alert")).toHaveCount(0);
    await expect(
      dialog.getByText("Add https://github.com/acme/web"),
    ).toBeVisible();
    await search.fill("github.com/acme/web");
    await expect(
      dialog.getByText("Add https://github.com/acme/web"),
    ).toBeVisible();
    await search.press("Enter");
    await expect(dialog.getByLabel("Name")).toHaveValue("web");
    await dialog.getByRole("button", { name: "Create workspace" }).click();
    await expect(dialog).toHaveCount(0);
    await expect
      .poll(async () => listed(await workspace(request, backend, "web")))
      .toEqual([{ url: "https://github.com/acme/web", directory: "web" }]);
  });

  test("an empty list makes an ordinary workspace, and the card says so", async ({
    page,
    request,
    backend,
  }) => {
    await openList(page, backend);
    const dialog = await openCreate(page);
    await addAddr(page, API);
    await dialog.getByRole("button", { name: "Remove repository 1" }).click();
    await expect(dialog).toContainText("No repository: empty disk");
    await expect(searchOf(page)).toBeFocused();
    await dialog.getByLabel("Name").fill("scratch");
    await dialog
      .getByRole("button", { name: "Create empty workspace" })
      .click();
    await expect(dialog).toHaveCount(0);
    await expect(card(page, "scratch")).toContainText("No repository");
    await staysEqual(
      page,
      async () => listed(await workspace(request, backend, "scratch")),
      [],
    );
  });

  test("a directory two rows share is flagged before the submit, with a free name, and clears when one changes", async ({
    page,
    request,
    backend,
  }) => {
    await openList(page, backend);
    const dialog = await openCreate(page);
    await addAddr(page, API);
    await addAddr(page, "https://gitlab.com/other/api.git");
    await expect(dirOf(page, 2)).toHaveAttribute("aria-invalid", "true");
    await expect(noteOf(page, 1)).toContainText(
      "Repository 2, the later one, also goes into api.",
    );
    await expect(noteOf(page, 2).getByRole("alert")).toHaveText(
      "Repository 1, the earlier one, also goes into api. Use another directory, such as api-2.",
    );
    // Computed styles: the flagged field and its message carry the danger colour, a clean one does not.
    const colours = await lineOf(page, 2).evaluate((row) => {
      const bad = row.querySelector<HTMLInputElement>(
        'input[aria-invalid="true"]',
      )!;
      const good = row.querySelector<HTMLInputElement>(
        "input:not([aria-invalid])",
      )!;
      const message =
        row.nextElementSibling!.querySelector<HTMLElement>("p.error")!;
      return {
        bad: getComputedStyle(bad).borderTopColor,
        good: getComputedStyle(good).borderTopColor,
        message: getComputedStyle(message).color,
      };
    });
    expect(colours.bad).not.toBe(colours.good);
    expect(colours.message).toBe(colours.bad);

    // Submitting changes nothing and puts focus on the first flagged field.
    const known = await workspaceNames(request, backend);
    await dialog.getByRole("button", { name: "Create workspace" }).click();
    await expect(dirOf(page, 1)).toBeFocused();
    await staysEmpty(page, madeBeyond(request, backend, known));

    await dirOf(page, 2).fill("api-2");
    await expect(dirOf(page, 2)).not.toHaveAttribute("aria-invalid", "true");
    await expect(dialog.getByTestId("repo-row").first()).not.toContainText(
      "also goes into",
    );
    await expect(dialog).not.toContainText("also goes into");
    await dialog.getByRole("button", { name: "Create workspace" }).click();
    await expect(dialog).toHaveCount(0);
    const made = await workspace(request, backend, "api");
    expect(made.repositories.map((r) => r.directory)).toEqual(["api", "api-2"]);
  });

  test("the same repository twice and a start folder that leaves the disk are refused before anything is made", async ({
    page,
    request,
    backend,
  }) => {
    await openList(page, backend);
    const known = await workspaceNames(request, backend);
    const dialog = await openCreate(page);
    await addAddr(page, "https://github.com/Acme/API.git");
    // The same repository in another spelling gets no line to add, and Enter adds nothing.
    await searchOf(page).fill("https://github.com/acme/api/");
    await expect(dialog.getByText(/^Add https/)).toHaveCount(0);
    await searchOf(page).press("Enter");
    await expect(dialog.getByTestId("repo-row")).toHaveCount(1);
    await openOptions(page);
    await dialog.getByLabel("Start folder").fill("../outside");
    await expect(dialog.getByLabel("Start folder")).toHaveAttribute(
      "aria-invalid",
      "true",
    );
    await dialog.getByRole("button", { name: "Create workspace" }).click();
    await expect(dialog.getByLabel("Start folder")).toBeFocused();
    await expect(dialog).toBeVisible();
    await staysEmpty(page, madeBeyond(request, backend, known));
  });

  test("the identity of a row, its switches and the start folder go to the service", async ({
    page,
    request,
    backend,
  }) => {
    await backend.control.reset("git-identities");
    await openList(page, backend);
    const dialog = await openCreate(page);
    await addAddr(page, "https://github.com/acme/ledger.git");
    await expect(
      lineOf(page, 1)
        .getByLabel(/^Git identity of /)
        .locator("option:checked"),
    ).toHaveText("Auto: Work");
    await addAddr(page, "https://github.com/someone/notes.git");
    await expect(
      lineOf(page, 2)
        .getByLabel(/^Git identity of /)
        .locator("option:checked"),
    ).toHaveText("Auto: Personal");
    await lineOf(page, 2)
      .getByRole("checkbox", { name: /^Push to / })
      .uncheck();
    await openOptions(page);
    await dialog.getByLabel("Start folder").fill("ledger");
    await dialog.getByRole("button", { name: "Create workspace" }).click();
    await expect(dialog).toHaveCount(0);
    const made = await workspace(request, backend, "ledger");
    expect(made.start_folder).toBe("ledger");
    // The service holds what the form sent: both identities on the workspace in the row order,
    // each repository's row, and the Push switch of the second row off.
    const gitAnswer = await request.get("/api/workspaces/ledger/git", {
      headers: auth(backend),
    });
    expect(gitAnswer.ok()).toBe(true);
    const git = (await gitAnswer.json()) as {
      identities: { label: string }[];
      repos: {
        host: string;
        owner: string;
        repo: string;
        pull: boolean;
        push: boolean;
      }[];
    };
    expect(git.identities.map((i) => i.label)).toEqual(["Work", "Personal"]);
    expect(
      git.repos.map(({ host, owner, repo, pull, push }) => ({
        repo: `${host}/${owner}/${repo}`,
        pull,
        push,
      })),
    ).toEqual([
      { repo: "github.com/acme/ledger", pull: true, push: true },
      { repo: "github.com/someone/notes", pull: true, push: false },
    ]);
    await page.goto("/workspaces/ledger/git");
    await expect(
      page.getByRole("checkbox", { name: "Push github.com/someone/notes" }),
    ).not.toBeChecked();
    await expect(
      page.getByRole("checkbox", { name: "Pull github.com/someone/notes" }),
    ).toBeChecked();
  });

  test("the controls are big enough to hit (WCAG 2.5.8) and the row's fields do not overflow the dialog", async ({
    page,
    backend,
  }) => {
    await openList(page, backend);
    const dialog = await openCreate(page);
    await addAddr(page, API);
    await addAddr(page, WEB);
    const controls = [
      searchOf(page),
      dialogOf(page).getByRole("button", { name: "Remove repository 1" }),
      dialogOf(page).getByRole("button", { name: "Remove repository 2" }),
      lineOf(page, 2).getByLabel(/^Git identity of /),
      dirOf(page, 2),
      // A checkbox is small by itself; its label is the target.
      lineOf(page, 2).locator("label.choice", { hasText: "push" }),
    ];
    for (const control of controls) {
      await control.scrollIntoViewIfNeeded();
      await boxSide(control, "width").toBeGreaterThanOrEqual(24);
      await boxSide(control, "height").toBeGreaterThanOrEqual(24);
      // One pixel of slack: WebKit lays a table cell out in 1/64 px steps and can end a control 1/32 px past the edge.
      await insideBy(dialog, control, 1).toBeGreaterThanOrEqual(0);
    }
  });
});

test.describe("a clone that fails", () => {
  test("is a notice naming the repository and git's reason as plain text, with the workspace as the way out, and goes away with its cause", async ({
    page,
    backend,
  }) => {
    await openList(page, backend);
    const dialog = await openCreate(page);
    await addAddr(page, API);
    await addAddr(page, WEB);
    await dialog.getByRole("button", { name: "Create workspace" }).click();
    await expect(dialog).toHaveCount(0);
    // Both clones ran in the fake; the host would have raised this for the one that failed.
    await expect(card(page, "api")).toContainText("Running");
    await backend.control.step({
      do: "problem",
      key: "clone:api:web",
      workspace: "api",
      title: `Could not clone ${WEB}`,
      detail: "fatal: repository not found <img src=x onerror=alert(1)>",
    });
    const notices = page.getByRole("region", { name: "Notices" });
    await expect(notices).toContainText(`Could not clone ${WEB}`);
    await expect(notices).toContainText("fatal: repository not found");
    // Guest text is text: no element came out of it.
    await expect(notices.locator("img")).toHaveCount(0);
    await notices.getByRole("link", { name: "Open workspace" }).click();
    await expect(page).toHaveURL(/\/workspaces\/api$/);
    // The create itself finished: the workspace is not busy and keeps both entries.
    await expect(
      page.getByRole("heading", { level: 1, name: "api", exact: true }),
    ).toBeVisible();
    await backend.control.step({ do: "clear_problem", key: "clone:api:web" });
    await expect(notices).not.toContainText("Could not clone");
  });
});

test.describe("the host note", () => {
  test("no row moves when the note under the rows loses a line", async ({
    page,
    backend,
  }) => {
    // A short window and three rows keep the screen scrolled, as it is on a small screen; the note's
    // answer (it goes once the last host is gone) comes after the change, while the press that
    // removes a row is still under way. Row 1 is a folder with no origin typed: a typed address,
    // a shorthand like acme/api included (it is github.com), always has a host to check, so only a
    // folder row 1 lets the note go when row 2 does, whatever the screen's width: a host dropped
    // from a list that stays wrapped in as many lines would move nothing, and prove nothing.
    await page.setViewportSize({ width: 1280, height: 420 });
    await openList(page, backend);
    const dialog = await openCreate(page);
    await dialog.getByRole("button", { name: "From folder…" }).click();
    await expect(lineOf(page, 1)).toBeVisible();
    await addAddr(page, DOCS);
    await addAddr(page, "https://codeberg.org/acme/tools.git");
    await expect(dialog.getByTestId("hosts-new")).toContainText("codeberg.org");
    const remove = (n: number) =>
      dialogOf(page).getByRole("button", { name: `Remove repository ${n}` });
    // The form is a screen now, so the page scrolls, not the form: scroll whatever holds it.
    const toEnd = () =>
      dialog.evaluate((el) => {
        el.lastElementChild?.scrollIntoView({ block: "end" });
      });
    const scrolls = () =>
      dialog.evaluate((el) => {
        for (let n = el.parentElement; n; n = n.parentElement) {
          if (n.scrollTop > 0) return true;
        }
        return false;
      });
    await toEnd();
    await expect.poll(scrolls).toBe(true);

    await remove(3).click();
    await expect(lineOf(page, 3)).toHaveCount(0);
    await expect(dialog.getByTestId("hosts-new")).not.toContainText(
      "codeberg.org",
    );
    await expect(dialog.getByTestId("hosts-new")).toContainText("gitlab.com");
    await toEnd();
    await expect.poll(() => remove(1).boundingBox()).not.toBeNull();
    await remove(2).click();
    await expect(lineOf(page, 2)).toHaveCount(0);
    await toEnd();
    await expect.poll(() => remove(1).boundingBox()).not.toBeNull();
    const before = await remove(1).boundingBox();
    // The answer for the shorter list arrives: the note is gone.
    await expect(dialog.getByTestId("hosts-new")).toHaveCount(0);
    await expect.poll(() => remove(1).boundingBox()).toEqual(before);
  });
});

test.describe("the row", () => {
  test("shows the first repository and how many more, or that there is none", async ({
    page,
    backend,
  }) => {
    await openList(page, backend);
    await expect(card(page, "web-shop")).toContainText("acme/web-shop");
    await expect(card(page, "web-shop")).not.toContainText("more");
    const dialog = await openCreate(page);
    await addAddr(page, API);
    await addAddr(page, WEB);
    await addAddr(page, CLI);
    await dialog.getByRole("button", { name: "Create workspace" }).click();
    await expect(card(page, "api")).toContainText("acme/api and 2 more");
  });
});

const stops = axeStops([
  ["two rows with a clash"],
  ["no repository", "refused"],
]);

for (const scheme of ["light", "dark"] as const) {
  for (const group of stops.groups) {
    test(`axe finds nothing in ${scheme}: ${group.join(", ")}`, async ({
      page,
      backend,
    }) => {
      const scan = stops.scanner(group);
      await page.emulateMedia({ colorScheme: scheme });
      const csp = await watchCsp(page);
      await openList(page, backend);
      const dialog = await openCreate(page);
      await addAddr(page, API);
      await addAddr(page, "https://gitlab.com/o/api.git");
      await dirOf(page, 2).click();
      await expect(dirOf(page, 2)).toHaveAttribute("aria-invalid", "true");
      await scan(page, "two rows with a clash");

      await dialog.getByRole("button", { name: "Create workspace" }).click();
      await expect(dirOf(page, 1)).toBeFocused();
      await scan(page, "refused");
      await dialog.getByRole("button", { name: "Remove repository 2" }).click();
      // The host note under the buttons drops gitlab.com 300 ms later and loses a line; the dialog
      // is scrolled to its end, so row 1 moves down with it and a press under way ends on nothing.
      await expect(dialog.getByTestId("hosts-new")).toContainText(
        "allows github.com for this workspace",
      );
      await dialog.getByRole("button", { name: "Remove repository 1" }).click();
      await expect(dialog).toContainText("No repository");
      await scan(page, "no repository");
      scan.done();
      await staysEmpty(page, csp);
    });
  }
}

test.describe("a checkout on this computer", () => {
  test("starts from a folder: its origin fills in the address, and a folder without .git is refused on its field", async ({
    page,
    request,
    backend,
  }) => {
    const base = mkdtempSync(join(tmpdir(), "puddle-e2e-checkout-"));
    try {
      const shop = join(base, "shop");
      mkdirSync(join(shop, ".git"), { recursive: true });
      writeFileSync(join(shop, ".git", "HEAD"), "ref: refs/heads/main\n");
      writeFileSync(
        join(shop, ".git", "config"),
        '[remote "origin"]\n\turl = https://github.com/acme/shop.git\n',
      );
      const plain = join(base, "plain");
      mkdirSync(plain);

      await openList(page, backend);
      const dialog = await openCreate(page);
      // A browser tab has no folder dialog: From folder adds a line to type the path into.
      await dialog.getByRole("button", { name: "From folder…" }).click();
      const folder = lineOf(page, 1).getByLabel("Folder of the checkout");
      await expect(folder).toBeVisible();
      // The origin is left empty: the host reads it from the checkout, the form does not.
      const origin = lineOf(page, 1).getByLabel(
        "Git repository (HTTPS, optional)",
      );
      await expect(origin).toHaveValue("");
      await expectNoAxeViolations(page, "the create form with a folder");

      await folder.fill(plain);
      await dialog.getByLabel("Name").fill("plain");
      await dialog.getByRole("button", { name: "Create workspace" }).click();
      await expect(folder).toHaveAttribute("aria-invalid", "true");
      await expect(noteOf(page, 1).getByRole("alert")).toContainText(
        "is not a git checkout: it has no .git",
      );

      await folder.fill(shop);
      await dialog.getByLabel("Name").fill("shop");
      await expect(dirOf(page, 1)).toHaveAttribute("placeholder", "shop");
      const sent = page.waitForRequest(
        (r) => r.method() === "POST" && r.url().endsWith("/workspaces"),
      );
      await dialog.getByRole("button", { name: "Create workspace" }).click();
      await expect
        .poll(
          async () =>
            (await sent).postDataJSON() as { repositories: unknown[] },
        )
        .toMatchObject({
          repositories: [{ url: "", local_path: shop }],
        });
      await expect(dialogOf(page)).toHaveCount(0);
      await expect(card(page, "shop")).toBeVisible();
      const made = await workspace(request, backend, "shop");
      expect(listed(made)).toEqual([
        { url: "https://github.com/acme/shop.git", directory: "shop" },
      ]);
    } finally {
      rmSync(base, { recursive: true, force: true });
    }
  });

  test("a browser tab offers no folder dialog; only the typed path", async ({
    page,
    backend,
  }) => {
    await openList(page, backend);
    const dialog = await openCreate(page);
    await dialog.getByRole("button", { name: "From folder…" }).click();
    await expect(
      lineOf(page, 1).getByLabel("Folder of the checkout"),
    ).toBeVisible();
    await expect(
      lineOf(page, 1).getByRole("button", { name: "Choose folder" }),
    ).toHaveCount(0);
  });

  test("the desktop app's Choose folder fills the field from the native dialog and a cancel leaves it", async ({
    page,
    backend,
  }) => {
    // The app's window has Tauri's bridge; the page's one call into it is the dialog plugin's
    // `open`, which this stand-in answers the way the plugin does (a path, or null on cancel).
    await page.addInitScript(() => {
      const w = window as unknown as {
        __answers: (string | null)[];
        __calls: unknown[];
        __TAURI_INTERNALS__: object;
      };
      w.__answers = [];
      w.__calls = [];
      w.__TAURI_INTERNALS__ = {
        invoke: async (command: string, args: unknown) => {
          w.__calls.push({ command, args });
          return w.__answers.shift() ?? null;
        },
      };
    });
    await openList(page, backend);
    const dialog = await openCreate(page);
    // In the app, From folder asks the native dialog: the first answer is null (a cancel), which
    // adds nothing; the next one is a path.
    await dialog.getByRole("button", { name: "From folder…" }).click();
    await expect(dialog.getByTestId("repo-row")).toHaveCount(0);
    await page.evaluate(() => {
      (window as unknown as { __answers: string[] }).__answers.push(
        "/home/you/Shop",
      );
    });
    await dialog.getByRole("button", { name: "From folder…" }).click();
    const folder = lineOf(page, 1).getByLabel("Folder of the checkout");
    const choose = lineOf(page, 1).getByRole("button", {
      name: "Choose folder",
    });
    await expect(choose).toBeVisible();
    await expectNoAxeViolations(page, "the folder field with its button");

    await expect(folder).toHaveValue("/home/you/Shop");
    await expect(dialog.getByLabel("Name")).toHaveValue("Shop");
    await expect
      .poll(() =>
        page.evaluate(
          () => (window as unknown as { __calls: unknown[] }).__calls,
        ),
      )
      .toEqual([
        {
          command: "plugin:dialog|open",
          args: {
            options: expect.objectContaining({
              directory: true,
              multiple: false,
            }) as unknown,
          },
        },
        {
          command: "plugin:dialog|open",
          args: {
            options: expect.objectContaining({
              directory: true,
              multiple: false,
            }) as unknown,
          },
        },
      ]);

    await choose.click();
    await expect(choose).toBeEnabled();
    await expect(folder).toHaveValue("/home/you/Shop");
  });
});

test.describe("validation speed", () => {
  // The bars are wall-clock from the keystroke to the message in a real browser against the real
  // backend, so they include Playwright's own round trips: generous for one frame, tight enough to
  // fail on a debounce timer (the old form waited 700 ms). Scaled by the job's CPU slowdown, as
  // every wall-clock bar is (support.ts: a loaded host asserts nothing about time).
  const LOCAL_MS = 250 * slowdown();
  const HOST_MS = 400 * slowdown();

  test("a refusal that needs no host shows at the keystroke, with no timer", async ({
    page,
    backend,
  }) => {
    await openList(page, backend);
    await openCreate(page);
    // One input event, then the clock starts: the typing itself is not what is measured.
    await searchOf(page).fill("https://user:pw@github.com/acme/api");
    await expect(dialogOf(page).getByRole("alert")).toContainText(
      "Remove the user name and password",
      { timeout: LOCAL_MS },
    );
  });

  test("the host check answers within 400 ms of the last keystroke", async ({
    page,
    backend,
  }) => {
    await openList(page, backend);
    await openCreate(page);
    await searchOf(page).focus();
    await page.keyboard.type("https://newhost.example.org/acme/api.git");
    await page.keyboard.press("Enter");
    await expect(
      dialogOf(page)
        .getByTestId("hosts-new")
        .or(dialogOf(page).getByTestId("hosts-blocked")),
    ).toBeVisible({ timeout: HOST_MS });
  });
});
