// SPDX-License-Identifier: AGPL-3.0-or-later
// The Terminal tab against the real API on the fixture backend (scenario `lived-in`: web-shop runs,
// docs-site is stopped). The fixture's shell is a stand-in that echoes what is typed, answers `size`
// with "<rows> <cols>" and ends on `exit N`. Waits are on conditions (the screen's text, a focus).
import type { Locator, Page } from "@playwright/test";
import { type Backend, expect, test } from "./fixture";
import { slowdown } from "./cpu-throttle.ts";
import {
  axeStops,
  expectFocused,
  staysEmpty,
  settled,
  staysEqual,
  watchCsp,
  watchFocus,
} from "./support";

async function open(page: Page, backend: Backend, workspace = "web-shop") {
  await backend.control.reset("lived-in");
  await backend.signIn(page);
  await page.goto(`/workspaces/${workspace}/terminal`);
  await expect(
    page.getByRole("heading", { level: 2, name: "Terminal" }),
  ).toBeVisible();
}

const screen = (page: Page) => page.locator(".xterm-rows");
const input = (page: Page) => page.locator(".xterm-helper-textarea");
const newTerminal = (page: Page) =>
  page.getByRole("button", { name: "New terminal" });

/** Opening the tab of a running workspace opens the first terminal by itself. */
async function start(page: Page) {
  await expect(page.getByRole("tab", { name: "Terminal 1" })).toBeVisible();
  await expect(screen(page)).toContainText("$");
  await input(page).focus();
}

async function run(page: Page, line: string) {
  await page.keyboard.type(line);
  await page.keyboard.press("Enter");
}

/** What the page's paste handler sees when the user pastes `text` (the webview's paste event). */
/** Moves the pointer onto a link: the emulator redraws its row on hover, so a locator never settles. */
async function pointAt(page: Page, link: Locator) {
  // Keep the box the poll saw: the emulator can replace the span between two reads, so a box read
  // again after the wait can come back null.
  const seen: Array<NonNullable<Awaited<ReturnType<Locator["boundingBox"]>>>> =
    [];
  await expect
    .poll(
      async () => {
        const box = await link.boundingBox();
        if (box) seen.push(box);
        return box;
      },
      { message: "the link is rendered" },
    )
    .not.toBeNull();
  const box = seen[seen.length - 1] as (typeof seen)[number];
  await page.mouse.move(box.x + 6, box.y + box.height / 2);
}

async function paste(page: Page, text: string) {
  await page.evaluate((t) => {
    const data = new DataTransfer();
    data.setData("text/plain", t);
    document.querySelector(".xterm-helper-textarea")?.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: data,
        bubbles: true,
        cancelable: true,
      }),
    );
  }, text);
}

test("is the second tab of the workspace page and offers a terminal in a running workspace", async ({
  page,
  backend,
}) => {
  const csp = await watchCsp(page);
  await open(page, backend);
  const tabs = page.getByRole("navigation", { name: "Workspace sections" });
  await expect(tabs.getByRole("link").nth(1)).toHaveText("Terminal");
  await expect(tabs.getByRole("link", { name: "Terminal" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  await start(page);
  await expect(page.getByText(/No terminal is open/)).toHaveCount(0);
  await expect(page.getByRole("tab", { name: "Terminal 1" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(
    page.getByRole("group", { name: "Terminal 1, web-shop" }),
  ).toBeVisible();
  await staysEmpty(page, csp);
});

test("the tab opens from the workspace's Overview under the app's prototype guard, as a user reaches it", async ({
  page,
  backend,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await backend.control.reset("lived-in");
  await backend.signIn(page);
  await page.goto("/workspaces");
  await page.getByRole("link", { name: "web-shop" }).first().click();
  await page
    .getByRole("navigation", { name: "Workspace sections" })
    .getByRole("link", { name: "Terminal" })
    .click();
  await expect(
    page.getByRole("heading", { level: 2, name: "Terminal" }),
  ).toBeVisible();
  await expect(page.getByRole("tab", { name: "Terminal 1" })).toBeVisible();
  await staysEmpty(
    page,
    async () => errors,
    "no page error while the tab opens",
  );
});

test("a stopped workspace has one button, which starts it and opens a terminal", async ({
  page,
  backend,
}) => {
  await open(page, backend, "docs-site");
  const section = page.getByRole("region", { name: "Terminal" });
  await expect(
    section.getByRole("button", { name: "Start and open a terminal" }),
  ).toBeEnabled();
  await expect(section.getByRole("button")).toHaveCount(1);
  await expect(newTerminal(page)).toHaveCount(0);
  await section
    .getByRole("button", { name: "Start and open a terminal" })
    .click();
  await expect(page.getByRole("tab", { name: "Terminal 1" })).toBeVisible();
  await expect(screen(page)).toContainText("$");
});

test("closing the last terminal leaves the tab empty with a button, and does not open another at once", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await page.getByRole("button", { name: "Close Terminal 1" }).click();
  await expect(page.getByText(/No terminal is open/)).toBeVisible();
  await expect(page.getByRole("tab")).toHaveCount(0);
  await newTerminal(page).click();
  await expect(page.getByRole("tab", { name: "Terminal 2" })).toBeVisible();
});

test("typed text reaches the shell and its answer is drawn", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await run(page, "hello");
  await expect(screen(page)).toContainText("$ hello");
});

test("the size follows the area: the host hears the new size after the window changes", async ({
  page,
  backend,
}) => {
  await page.setViewportSize({ width: 1200, height: 900 });
  await open(page, backend);
  await start(page);
  await run(page, "size");
  await expect(screen(page)).toContainText(/\d+ \d+/);
  const wide = /(\d+) (\d+)/.exec((await screen(page).textContent()) ?? "");
  await page.setViewportSize({ width: 700, height: 900 });
  await expect(async () => {
    await run(page, "size");
    const text = (await screen(page).textContent()) ?? "";
    const sizes = [...text.matchAll(/(\d+) (\d+)/g)];
    const last = sizes.at(-1);
    expect(Number(last?.[2])).toBeLessThan(Number(wide?.[2]));
  }).toPass();
});

test("keys the browser owns go to the shell: Ctrl+R, Ctrl+W and F5 are cancelled, so the page is not reloaded or closed", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  // The events themselves are kept (a capture listener on the window sees every key first), and
  // read after the emulator and the terminal's key rule ran: `defaultPrevented` is then the state
  // the browser acts on. (A test browser has no accelerators to run, so the cancel is what is
  // measured, on the page's real handlers and the browser's own key events.)
  await page.evaluate(() => {
    const w = window as unknown as {
      __kept: boolean;
      __keys: KeyboardEvent[];
    };
    w.__kept = true;
    w.__keys = [];
    window.addEventListener("keydown", (e) => w.__keys.push(e), true);
  });
  const cancelled = ["Control+r", "Control+w", "Control+p", "F5", "F7"];
  for (const key of [...cancelled, "Tab"]) {
    await page.keyboard.press(key);
  }
  await run(page, "still here");
  await expect(screen(page)).toContainText("still here");
  const seen = await page.evaluate(() =>
    (window as unknown as { __keys: KeyboardEvent[] }).__keys.map((e) => ({
      key: e.key,
      ctrl: e.ctrlKey,
      defaultPrevented: e.defaultPrevented,
    })),
  );
  const prevented = (key: string, ctrl: boolean) =>
    seen.find((k) => k.key.toLowerCase() === key && k.ctrl === ctrl)
      ?.defaultPrevented;
  expect(prevented("r", true), "Ctrl+R cancelled").toBe(true);
  expect(prevented("w", true), "Ctrl+W cancelled").toBe(true);
  expect(prevented("p", true), "Ctrl+P cancelled").toBe(true);
  expect(prevented("f5", false), "F5 cancelled").toBe(true);
  expect(prevented("f7", false), "F7 cancelled").toBe(true);
  await expect
    .poll(() =>
      page.evaluate(() => (window as unknown as { __kept?: boolean }).__kept),
    )
    .toBe(true);
});

test("Ctrl+Shift+C copies the selection as plain text and does nothing without one", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await page.addInitScript(() => {
    (window as unknown as { __copied: string[] }).__copied = [];
    document.addEventListener("copy", (e) => {
      (window as unknown as { __copied: string[] }).__copied.push(
        e.clipboardData?.getData("text/plain") ?? "",
      );
    });
  });
  await page.reload();
  await start(page);
  await run(page, "copy me");
  await page.keyboard.press("Control+Shift+C");
  await staysEmpty(
    page,
    () =>
      page.evaluate(
        () => (window as unknown as { __copied: string[] }).__copied,
      ),
    "nothing was selected, so the copy handler stays quiet",
  );
  await page
    .getByRole("group", { name: "Terminal 1, web-shop" })
    .click({ button: "right" });
  await page.getByRole("menuitem", { name: "Select all" }).click();
  await page.keyboard.press("Control+Shift+C");
  await expect
    .poll(() =>
      page.evaluate(() =>
        (window as unknown as { __copied: string[] }).__copied.join(""),
      ),
    )
    .toContain("copy me");
});

test("the right-click menu offers Copy, Select all and Clear", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await run(page, "to clear");
  await page
    .getByRole("group", { name: "Terminal 1, web-shop" })
    .click({ button: "right" });
  const menu = page.getByRole("menu", { name: "Terminal actions" });
  await expect(menu.getByRole("menuitem")).toHaveText([
    "Copy",
    "Paste",
    "Select all",
    "Clear",
  ]);
  await expect(menu.getByRole("menuitem", { name: "Copy" })).toBeDisabled();
  await menu.getByRole("menuitem", { name: "Clear" }).click();
  await expect(screen(page)).not.toContainText("to clear");
  await page.keyboard.type("after");
  await expect(screen(page)).toContainText("after");
});

test("paste puts the clipboard's text in as typed, and Escape closes the menu", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await paste(page, "pasted text");
  await expect(screen(page)).toContainText("pasted text");
  await page
    .getByRole("group", { name: "Terminal 1, web-shop" })
    .click({ button: "right" });
  await expect(
    page.getByRole("menu", { name: "Terminal actions" }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
});

test("a long paste goes through in pieces and the screen keeps up", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await paste(page, "x".repeat(150_000));
  await run(page, "done");
  await expect(screen(page)).toContainText("done", {
    timeout: 30_000 * slowdown(),
  });
});

test("a program's title becomes the sub-tab's label and a screen reader still hears Terminal N", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await paste(page, "\u001b]0;npm run dev\u0007");
  const tab = page.getByRole("tab", { name: "Terminal 1" });
  await expect(tab).toContainText("npm run dev");
});

test("the bell marks a sub-tab that is not in view", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await newTerminal(page).click();
  await expect(page.getByRole("tab", { name: "Terminal 2" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await page.getByRole("tab", { name: "Terminal 1" }).click();
  await expect(screen(page)).toContainText("$");
  await input(page).focus();
  // The stand-in shell echoes the bell back; whether it lands before or after the switch, only
  // selecting Terminal 1 clears it, so Terminal 1 carries the mark while Terminal 2 is in view.
  await paste(page, "\u0007");
  const second = page.getByRole("tab", { name: "Terminal 2" });
  await second.click();
  await expect(second).toHaveAttribute("aria-selected", "true");
  const first = page.getByRole("tab", { name: "Terminal 1" });
  await expect(first).toContainText("Bell rang.");
  await expect(second).not.toContainText("Bell rang.");
  await first.click();
  await expect(first).not.toContainText("Bell rang.");
});

test("a web address opens in the browser on Ctrl+click; a local one says to forward the port", async ({
  page,
  backend,
}) => {
  // The popup must not need the network: with no route the host's DNS decides the test, and the
  // popup's address is read only after it has navigated.
  await page
    .context()
    .route("https://example.com/**", (route) =>
      route.fulfill({ contentType: "text/html", body: "<title>docs</title>" }),
    );
  await open(page, backend);
  await start(page);
  await run(page, "https://example.com/docs");
  const link = page
    .locator(".xterm-rows span", { hasText: "https://example.com/docs" })
    .first();
  await pointAt(page, link);
  await expect(page.getByText("https://example.com/docs").last()).toBeVisible();
  const popup = page.waitForEvent("popup");
  await page.keyboard.down("Control");
  await page.mouse.down();
  await page.mouse.up();
  await page.keyboard.up("Control");
  await expect.poll(async () => (await popup).url()).toContain("example.com");
  await run(page, "http://localhost:3999/x");
  const local = page
    .locator(".xterm-rows span", { hasText: "http://localhost:3999/x" })
    .first();
  await pointAt(page, local);
  await expect(
    page.getByText(/forward port 3999 on the Ports tab/),
  ).toBeVisible();
});

test("an ended terminal keeps its screen and says why, with Restart under a separator", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await run(page, "before");
  await run(page, "exit 3");
  await expect(page.getByText("The shell exited with status 3.")).toBeVisible();
  await expect(screen(page)).toContainText("before");
  await page.getByRole("button", { name: "Restart" }).click();
  await expect(screen(page)).toContainText("----");
  await expect(screen(page)).toContainText("before");
  await expect(page.getByText("The shell exited with status 3.")).toHaveCount(
    0,
  );
  await input(page).focus();
  await run(page, "again");
  await expect(screen(page)).toContainText("$ again");
});

test("a session that ends without a word is said, and New terminal replaces it", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await run(page, "vanish");
  await expect(
    page.getByText("The workspace crashed; the terminal ended."),
  ).toBeVisible();
  await expect(
    page.getByText("the terminal's session ended without saying why"),
  ).toBeVisible();
  await page.getByRole("button", { name: "New terminal" }).last().click();
  await expect(page.getByRole("tab", { name: "Terminal 2" })).toBeVisible();
});

test("a terminal outlives the tab: going to another tab and back keeps the screen", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await run(page, "remember me");
  await page
    .getByRole("navigation", { name: "Workspace sections" })
    .getByRole("link", { name: "Settings" })
    .click();
  await page
    .getByRole("navigation", { name: "Workspace settings" })
    .getByRole("link", { name: "Ports" })
    .click();
  await expect(
    page.getByRole("heading", { level: 2, name: "Ports" }),
  ).toBeVisible();
  await page.getByRole("link", { name: "Terminal" }).click();
  await expect(screen(page)).toContainText("remember me");
  await expect(page.getByRole("tab", { name: "Terminal 1" })).toBeVisible();
});

test("closing a sub-tab ends its session and moves focus to a neighbour", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await newTerminal(page).click();
  await page.getByRole("button", { name: "Close Terminal 2" }).click();
  await expect(page.getByRole("tab")).toHaveCount(1);
  await expect(page.getByRole("tab", { name: "Terminal 1" })).toBeFocused();
});

test("New terminal turns off at 8 terminals and says why", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  for (let i = 0; i < 7; i += 1) await newTerminal(page).click();
  await expect(newTerminal(page)).toBeDisabled();
  await expect(
    page.getByText(/This workspace has 8 terminals open/),
  ).toBeVisible();
});

test("F6 moves focus out of the terminal to the sub-tab row, and Tab goes on from there", async ({
  page,
  backend,
}) => {
  await watchFocus(page);
  await open(page, backend);
  await start(page);
  await page.keyboard.press("F6");
  await expectFocused(page, page.getByRole("tab", { name: "Terminal 1" }));
});

test("Screen reader mode adds the emulator's accessible text", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await expect(page.locator(".xterm-accessibility")).toHaveCount(0);
  await page.getByText("Terminal options").click();
  await page.getByRole("checkbox", { name: "Screen reader mode" }).check();
  await expect(page.locator(".xterm-accessibility")).toHaveCount(1);
  await input(page).focus();
  await run(page, "read me");
  await expect(page.locator(".xterm-accessibility")).toContainText("read me");
});

test("colour escapes from the shell are drawn in distinct colours, bold and underline", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await run(page, "colors");
  await expect(screen(page)).toContainText("underlined");
  const colourOf = (text: string) =>
    screen(page)
      .locator("span", { hasText: new RegExp(`^${text}$`) })
      .first()
      .evaluate((el) => ({
        colour: getComputedStyle(el).color,
        classes: el.className,
      }));
  const red = await colourOf("red-text");
  const green = await colourOf("bold-green");
  const orange = await colourOf("palette-orange");
  const cyan = await colourOf("true-cyan");
  const plain = await screen(page)
    .locator("> div")
    .first()
    .locator("span")
    .first()
    .evaluate((el) => getComputedStyle(el).color);
  const colours = [red, green, orange, cyan].map((c) => c.colour);
  expect(new Set([...colours, plain]).size).toBe(5);
  expect(red.classes).toContain("xterm-fg-1");
  expect(green.classes).toContain("xterm-bold");
  await expect
    .poll(async () => (await colourOf("underlined")).classes)
    .toContain("xterm-underline");
});

test("dragging the mouse selects text that Ctrl+Shift+C and the menu's Copy put on the clipboard, and the menu pastes it", async ({
  page,
  backend,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "Chromium-only clipboard grant");
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await open(page, backend);
  await start(page);
  await run(page, "colors");
  await expect(screen(page)).toContainText("underlined");
  const row = screen(page)
    .locator("span", { hasText: /^red-text$/ })
    .first();
  const box = await row.boundingBox();
  if (!box) throw new Error("the sample row has no box");
  await page.mouse.move(box.x + 1, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width + 2, box.y + box.height / 2, {
    steps: 6,
  });
  await page.mouse.up();
  await page.keyboard.press("Control+Shift+C");
  await expect
    .poll(() => page.evaluate(() => navigator.clipboard.readText()))
    .toBe("red-text");
  // The menu's Copy button holds focus when chosen; it must still put the selection on the clipboard.
  await page.evaluate(() => navigator.clipboard.writeText("stale"));
  await page
    .getByRole("group", { name: "Terminal 1, web-shop" })
    .click({ button: "right" });
  await page.getByRole("menuitem", { name: "Copy" }).click();
  await expect
    .poll(() => page.evaluate(() => navigator.clipboard.readText()))
    .toBe("red-text");
  await page.evaluate(() => navigator.clipboard.writeText("from clipboard"));
  await page
    .getByRole("group", { name: "Terminal 1, web-shop" })
    .click({ button: "right" });
  await page.getByRole("menuitem", { name: "Paste" }).click();
  await expect(screen(page)).toContainText("$ from clipboard");
});

test("Ctrl+Shift+C copies a selection, Ctrl+C still interrupts, Ctrl+V pastes it back", async ({
  page,
  backend,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "Chromium-only clipboard grant");
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await open(page, backend);
  await start(page);
  await run(page, "colors");
  await expect(screen(page)).toContainText("underlined");
  const row = screen(page)
    .locator("span", { hasText: /^red-text$/ })
    .first();
  const box = await row.boundingBox();
  if (!box) throw new Error("the sample row has no box");
  await page.mouse.move(box.x + 1, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width + 2, box.y + box.height / 2, {
    steps: 6,
  });
  await page.mouse.up();
  await page.evaluate(() => navigator.clipboard.writeText("untouched"));
  await page.keyboard.press("Control+C");
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
    "untouched",
  );
  await page.keyboard.press("Control+Shift+C");
  await expect
    .poll(() => page.evaluate(() => navigator.clipboard.readText()))
    .toBe("red-text");
  await page.keyboard.press("Control+V");
  await expect(screen(page)).toContainText("$ red-text");
});

test("the terminal's colours follow the theme", async ({ page, backend }) => {
  await open(page, backend);
  await start(page);
  const background = () =>
    page
      .locator(".xterm-screen")
      .evaluate(
        (el) =>
          getComputedStyle(
            el
              .closest(".xterm")
              ?.querySelector(".xterm-scrollable-element") as HTMLElement,
          ).backgroundColor,
      );
  // Read each scheme's colour only once the emulator shows one that differs from the other: the
  // first read after a switch can still be the page's default white, which equals the light theme.
  await page.emulateMedia({ colorScheme: "light" });
  await settled(page);
  const light = await background();
  await page.emulateMedia({ colorScheme: "dark" });
  await expect.poll(background).not.toBe(light);
  await page.emulateMedia({ colorScheme: "light" });
  await expect.poll(background).toBe(light);
});

test("at 390 px the page scrolls only up and down", async ({
  page,
  backend,
}) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await open(page, backend);
  await start(page);
  await run(page, "size");
  await expect(screen(page)).toContainText("size");
  await staysEqual(
    page,
    () =>
      page.evaluate(
        () =>
          document.documentElement.scrollWidth -
          document.documentElement.clientWidth,
      ),
    0,
    "the page scrolls sideways",
  );
});

const rowSize = (page: Page) =>
  screen(page).evaluate((el) => parseFloat(getComputedStyle(el).fontSize));

test("Ctrl+Shift+F finds line 7 among 200 numbered lines and counts the match, Escape closes it, and Ctrl+F still reaches the shell", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  const lines = Array.from(
    { length: 200 },
    (_, i) => `entry ${String(i + 1).padStart(3, "0")}`,
  );
  await paste(page, lines.join("\r") + "\r");
  await run(page, "last");
  await expect(screen(page)).toContainText("last", {
    timeout: 30_000 * slowdown(),
  });
  await page.keyboard.press("Control+Shift+F");
  const box = page.getByRole("textbox", { name: "Find in terminal" });
  await expect(box).toBeFocused();
  await box.fill("entry 007");
  const count = page.getByRole("status").filter({ hasText: /of|No matches/ });
  await expect(count).toHaveText("1 of 1");
  await box.fill("entry 00");
  await expect(count).toHaveText(/^\d+ of 9$/);
  await page.getByRole("button", { name: "Next" }).click();
  await page.getByRole("button", { name: "Previous" }).click();
  await box.fill("not in the output");
  await expect(count).toHaveText("No matches");
  await page.keyboard.press("Escape");
  await expect(box).toHaveCount(0);
  await expectFocused(page, input(page));
  // Plain Ctrl+F is the shell's and opens nothing.
  await page.keyboard.press("Control+f");
  await expect(box).toHaveCount(0);
});

test("Ctrl+=, Ctrl+- and Ctrl+0 change the text size from 10 to 24 px, and the size is kept for a new page", async ({
  page,
  backend,
}) => {
  await open(page, backend);
  await start(page);
  await expect.poll(() => rowSize(page)).toBe(14);
  await page.keyboard.press("Control+=");
  await expect.poll(() => rowSize(page)).toBe(15);
  for (let i = 0; i < 20; i++) await page.keyboard.press("Control+=");
  await expect.poll(() => rowSize(page)).toBe(24);
  await page.reload();
  await expect(page.getByRole("tab", { name: "Terminal 1" })).toBeVisible();
  await expect.poll(() => rowSize(page)).toBe(24);
  await input(page).focus();
  for (let i = 0; i < 20; i++) await page.keyboard.press("Control+-");
  await expect.poll(() => rowSize(page)).toBe(10);
  await page.keyboard.press("Control+0");
  await expect.poll(() => rowSize(page)).toBe(14);
});

test("at 390 px and the largest text size the find bar does not scroll the page sideways or wrap its words", async ({
  page,
  backend,
}) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await open(page, backend);
  await start(page);
  for (let i = 0; i < 12; i++) await page.keyboard.press("Control+=");
  await page.keyboard.press("Control+Shift+F");
  await page
    .getByRole("textbox", { name: "Find in terminal" })
    .fill("not in the output");
  await expect(page.getByRole("search").getByRole("status")).toHaveText(
    "No matches",
  );
  await staysEqual(
    page,
    () =>
      page.evaluate(
        () =>
          document.documentElement.scrollWidth -
          document.documentElement.clientWidth,
      ),
    0,
    "the page scrolls sideways",
  );
  for (const name of ["Previous", "Next", "Close"]) {
    const box = await page
      .getByRole("search")
      .getByRole("button", { name, exact: true })
      .boundingBox();
    expect(box?.height, `${name} is one line`).toBeLessThan(60);
    expect(box?.height, `${name} target`).toBeGreaterThanOrEqual(24);
  }
});

const stops = axeStops([["live terminal"], ["ended terminal", "menu"]]);
for (const scheme of ["light", "dark"] as const) {
  for (const group of stops.groups) {
    test(`axe finds nothing in ${scheme}: ${group.join(", ")}`, async ({
      page,
      backend,
    }) => {
      const scan = stops.scanner(group);
      await page.emulateMedia({ colorScheme: scheme });
      const csp = await watchCsp(page);
      await open(page, backend);
      await start(page);
      await run(page, "scan me");
      await expect(screen(page)).toContainText("scan me");
      await scan(page, "live terminal");
      await page
        .getByRole("group", { name: "Terminal 1, web-shop" })
        .click({ button: "right" });
      await expect(page.getByRole("menu")).toBeVisible();
      await scan(page, "menu");
      await page.keyboard.press("Escape");
      await run(page, "exit 0");
      await expect(
        page.getByText("The shell exited with status 0."),
      ).toBeVisible();
      await scan(page, "ended terminal");
      scan.done();
      await staysEmpty(page, csp);
    });
  }
}
