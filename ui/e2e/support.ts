// SPDX-License-Identifier: AGPL-3.0-or-later
import AxeBuilder from "@axe-core/playwright";
import {
  expect,
  test as base,
  type APIRequestContext,
  type APIResponse,
  type Locator,
  type Page,
} from "@playwright/test";
import { readFileSync } from "node:fs";
import { slowdown, throttleCpu } from "./cpu-throttle.ts";
import { guardPrototype } from "./prototype-guard.ts";
import { pageAt } from "./routes.ts";

export { PAGES, routesFor, type Gate } from "./routes.ts";

function connection(): { url: string; token: string } {
  const file = process.env["PUDDLE_E2E_CONNECTION"];
  if (!file)
    throw new Error(
      "PUDDLE_E2E_CONNECTION is not set (see playwright.config.ts)",
    );
  return JSON.parse(readFileSync(file, "utf8")) as {
    url: string;
    token: string;
  };
}

/**
 * A host name as the app draws it: split into bold and plain parts, a port after it. Matches the
 * whole text of one name (a port is allowed), never a part of a longer one. `:text-is` cannot do
 * this: it does not match an element whose text is spread over child elements.
 */
export function hostName(scope: Page | Locator, host: string): Locator {
  if (host.includes("'")) throw new Error(`host name with a quote: ${host}`);
  const text = "normalize-space(.)";
  const rest = `substring-after(${text}, '${host}:')`;
  const isHost = `${text} = '${host}'`;
  const hasPort = `starts-with(${text}, '${host}:') and ${rest} != '' and translate(${rest}, '0123456789', '') = ''`;
  return scope.locator(
    `xpath=.//span[contains(concat(' ', normalize-space(@class), ' '), ' host ')][${isHost} or (${hasPort})]`,
  );
}

/** What the host says about CPUs: the computer's cores, its maximum and its default count. */
export async function cpuLimits(
  request: APIRequestContext,
  token: string,
): Promise<{ max_cpus: number; host_cpus: number; default_cpus: number }> {
  const r = await request.get("/api/settings", {
    headers: { Authorization: `Bearer ${token}` },
  });
  expect(r.ok()).toBe(true);
  return (
    (await r.json()) as {
      effective_limits: {
        max_cpus: number;
        host_cpus: number;
        default_cpus: number;
      };
    }
  ).effective_limits;
}

/**
 * Saves global settings through the API as a client does: reads the current ones, lays `patch`
 * (one section, e.g. `{ ui: { density } }`) over them and sends them back with the `revision`
 * they were read at. Returns the response, so a test can also check a refusal.
 */
export async function saveGlobalSettings(
  request: APIRequestContext,
  token: string,
  patch: Record<string, Record<string, unknown>>,
): Promise<APIResponse> {
  const headers = { Authorization: `Bearer ${token}` };
  const read = await request.get("/api/settings", { headers });
  expect(read.ok()).toBe(true);
  const view = (await read.json()) as Record<
    string,
    Record<string, unknown>
  > & {
    revision: string;
  };
  const section = (key: string) => ({ ...view[key], ...patch[key] });
  return request.put("/api/settings", {
    headers,
    data: {
      workspace_defaults: section("workspace_defaults"),
      vscode_server: section("vscode_server"),
      ui: section("ui"),
      tools: section("tools"),
      limits: section("limits"),
      revision: view.revision,
    },
  });
}

/** What the desktop shell's init script does: hand the page `token` before the app starts. */
export async function signInWithToken(
  page: Page,
  token: string,
): Promise<void> {
  await guardPrototype(page);
  await page.addInitScript((t) => {
    (window as unknown as { __PUDDLE__: { token: string } }).__PUDDLE__ = {
      token: t,
    };
  }, token);
  // The click guard waits 0.5 s on every row; only the guard's own specs want that wait.
  await page.addInitScript(() => {
    (globalThis as { __PUDDLE_SETTLE_MS__?: number }).__PUDDLE_SETTLE_MS__ = 0;
  });
}

/** `signInWithToken` with the token of the shared backend the run's connection file names. */
export async function signIn(page: Page): Promise<void> {
  await signInWithToken(page, connection().token);
}

/** Records Content-Security-Policy violations (there must be none). */
export async function watchCsp(page: Page): Promise<() => Promise<string[]>> {
  await page.addInitScript(() => {
    const seen: string[] = [];
    (window as unknown as { __csp: string[] }).__csp = seen;
    document.addEventListener("securitypolicyviolation", (e) => {
      seen.push(`${e.violatedDirective}: ${e.blockedURI}`);
    });
  });
  return () =>
    page.evaluate(() => (window as unknown as { __csp: string[] }).__csp);
}

type FocusWindow = {
  __focusLog: string[];
  __focusNow: () => string;
};

/**
 * Starts the focus history `expectFocused` prints: every focus change, key press and click on the
 * page, with the time and a short description of the element, oldest dropped past 60 entries.
 * Call it before the first `goto`.
 */
export async function watchFocus(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const log: string[] = [];
    const describe = (n: EventTarget | null) => {
      if (!(n instanceof Element)) return String(n);
      const id = n.id ? `#${n.id}` : "";
      const name = n.getAttribute("aria-label") ?? n.textContent?.trim() ?? "";
      return `${n.tagName.toLowerCase()}${id} "${name.slice(0, 30)}"`;
    };
    const w = window as unknown as FocusWindow;
    w.__focusLog = log;
    w.__focusNow = () => describe(document.activeElement);
    const note = (what: string, target: EventTarget | null, more = "") => {
      log.push(
        `${Math.round(performance.now())}ms ${what} ${describe(target)}${more}`,
      );
      if (log.length > 60) log.shift();
    };
    for (const kind of ["focusin", "focusout"])
      window.addEventListener(kind, (e) => note(kind, e.target), true);
    window.addEventListener(
      "keydown",
      (e) => note("keydown", e.target, ` ${e.key}`),
      true,
    );
    window.addEventListener("click", (e) => note("click", e.target), true);
  });
}

/**
 * `expect(locator).toBeFocused()` that, on a miss, prints what had the focus instead and the focus
 * history, so a failure on a machine we cannot attach to still says who took the focus. Needs
 * `watchFocus(page)` first (the history is empty without it).
 */
export async function expectFocused(
  page: Page,
  locator: Locator,
): Promise<void> {
  try {
    await expect(locator).toBeFocused();
  } catch (error) {
    const seen = await page
      .evaluate(() => {
        const w = window as unknown as Partial<FocusWindow>;
        return {
          active: w.__focusNow?.() ?? "(watchFocus was not called)",
          hasFocus: String(document.hasFocus()),
          history: w.__focusLog ?? [],
        };
      })
      .catch((e: unknown) => ({
        active: `unreadable: ${String(e)}`,
        hasFocus: "unknown",
        history: [] as string[],
      }));
    const report = [
      `focus miss on ${String(locator)}`,
      `active element: ${seen.active} (document.hasFocus(): ${seen.hasFocus})`,
      "focus history, oldest first:",
      ...seen.history.map((line) => `  ${line}`),
    ].join("\n");
    console.error(report);
    await test
      .info()
      .attach("focus-miss", { body: report, contentType: "text/plain" });
    throw error;
  }
}

/**
 * What one axe scan adds to the test's time limit. The default 30 s is the limit of a test of one
 * screen, and a scan is the dearest step of one: about 1 s on a quiet machine and 8 to 12 s from the
 * click that opened the state to the scan's answer on a starved one (WebKit on 2 CPUs under 8 busy
 * loops, the stress job's starving), where a walk of two scans took 21 to 29 s and 2 of 48 ran
 * over 30 s. The gate run that failed was at load 335 on 40 cores. A test asserts nothing about
 * time there, so its limit only guards a hang: each scan brings 30 s (2.5 times the worst
 * measured), and each wait inside a walk keeps its own 15 s that names what the page did not show.
 */
export const AXE_SCAN_ALLOWANCE_MS = 30_000;

/**
 * The wait for a list that follows the service: a change made behind the page's back reaches it by
 * event, or at the latest by the inbox's 5 s poll, so the bound is four polls. It is a ceiling for a
 * starved browser (whole tests took 3 to 11 s on a starved WebKit and Chromium, so the waits inside them
 * took less), not a latency the tests claim.
 */
export const CONVERGE_WAIT_MS = 20_000;

/**
 * Waits until a request that arrived while the page was open is on screen. It is drawn at once; the
 * click guard, not a hold, keeps its arrival from taking a click.
 */
export async function showArrived(
  page: Page,
  row: Locator,
  timeout: number = CONVERGE_WAIT_MS,
): Promise<void> {
  await expect(row).toBeVisible({ timeout });
}

/**
 * The wait after the API restarts: the page's event stream reconnects after 1, 2, 5 and 10 s of backoff
 * at most (18 s in all) and then refetches, so a shorter wait would fail on the backoff alone.
 */
export const RECONNECT_WAIT_MS = 20_000;

/**
 * axe with the tags the project's bar names (WCAG 2.0 to 2.2, A and AA).
 *
 * A scan used to cost 1 to 2 s on an idle machine for a page of 200 to 400 elements and 3 to 5 s on the
 * loaded CI host, and a test that scans five states spent most of its 30 s on it. Less than half of
 * that was axe's rules: the builder's default run sends axe's 1.3 MB source to the page twice and
 * opens a second browser page to merge the results. Here the source goes into a document at its
 * first scan only, and the run stays in the page (the builder's legacy mode). The rule set is
 * unchanged.
 */
export async function axeViolations(page: Page) {
  // A scan runs in the middle of a test, so the limit grows when the scan starts (and by the factor the stress job declared).
  const info = base.info();
  info.setTimeout(info.timeout + AXE_SCAN_ALLOWANCE_MS * slowdown());
  // Legacy mode does not look into cross-origin frames: the app has none, and a page that gains
  // one must say so here instead of passing unscanned.
  if (page.frames().length > 1)
    throw new Error("a frame on the page: axeViolations does not scan frames");
  // The first scan of a document brings axe in; later ones find it there, so the builder is given a
  // script that does nothing instead of the 1.3 MB source.
  const present = await page.evaluate(() => "axe" in window);
  const results = await new AxeBuilder(
    present ? { page, axeSource: "0" } : { page },
  )
    .setLegacyMode()
    .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
    .analyze();
  // Nothing passed and nothing failed: axe looked at an empty page, which is not a clean scan.
  if (results.passes.length + results.violations.length === 0)
    throw new Error("axe ran no rules on the page");
  return results.violations.map(
    (v) =>
      `${v.id}: ${v.nodes
        .map(
          (n) =>
            `${n.target.join(" ")} (${(n.any[0]?.message ?? n.failureSummary ?? "").replace(/\s+/g, " ")})`,
        )
        .join(", ")}`,
  );
}

/**
 * Words split over two lines, and buttons or column headers whose text takes more than one, in the
 * first element `within` (a CSS selector) matches: the whole page by default, a dialog or menu to
 * leave the page behind it out.
 */
export async function wraps(page: Page, within = "body"): Promise<string[]> {
  return page.evaluate((within) => {
    const scope = document.querySelector(within);
    if (!scope) return [`nothing matches ${within}`];
    const found: string[] = [];
    const lines = (range: Range) =>
      new Set(
        Array.from(range.getClientRects())
          .filter((r) => r.width > 0)
          .map((r) => Math.round(r.top / 4)),
      ).size;
    const visible = (el: Element) => {
      const box = el.getBoundingClientRect();
      return box.width > 0 && box.height > 0;
    };
    const walker = document.createTreeWalker(scope, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const parent = node.parentElement;
      if (
        !parent ||
        !visible(parent) ||
        parent.closest("script,style,pre,code")
      )
        continue;
      const text = node.textContent ?? "";
      // A hyphen is a legal place to break a line, so "sign-in" is the words "sign-" and "in".
      for (const word of text.matchAll(/[^\s-]+-?|-+/g)) {
        const range = document.createRange();
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        if (lines(range) > 1)
          found.push(
            `word "${word[0]}" breaks in <${parent.tagName.toLowerCase()}>`,
          );
      }
    }
    // The list of settings pages holds sentence-like labels that wrap at the largest text size.
    // A column header, as `base.css` keeps it on one line; a row header holds a label and its hint.
    const single =
      "button,[role=button],.btn,thead th,th[scope=col],nav:not([aria-label='Settings pages']) a,[role=columnheader]";
    for (const el of scope.querySelectorAll(single)) {
      if (!visible(el)) continue;
      // Only the label's own text counts: an icon sits at its own height, and screen-reader-only
      // text is positioned out of the line.
      const tops = new Set<number>();
      const own = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      for (let node = own.nextNode(); node; node = own.nextNode()) {
        if (
          !node.textContent?.trim() ||
          node.parentElement?.closest(".visually-hidden")
        )
          continue;
        const range = document.createRange();
        range.selectNodeContents(node);
        for (const r of range.getClientRects())
          if (r.width > 0) tops.add(Math.round((r.top + r.height / 2) / 4));
      }
      if (tops.size > 1)
        found.push(
          `<${el.tagName.toLowerCase()}> "${(el.textContent ?? "").trim().slice(0, 40)}" takes several lines`,
        );
    }
    return found.slice(0, 10);
  }, within);
}

/**
 * Waits, with positive signals, for the page to stop changing on its own: fonts loaded and every
 * finite animation or transition finished (a looping one never ends, so it is left alone). Call it
 * after the wait for the thing under test, before a read of what must be absent.
 */
export async function settled(page: Page): Promise<void> {
  await page.evaluate(async () => {
    await document.fonts.ready;
    await Promise.all(
      document
        .getAnimations()
        .filter((a) => a.effect?.getComputedTiming().iterations !== Infinity)
        .map((a) => a.finished.catch(() => undefined)),
    );
  });
}

/**
 * Elements inside `column` whose right edge is past the column's own right edge, as strings naming
 * each element and the overshoot in px; empty when the column holds all of its content. A sidebar
 * whose grid track grows to its widest child (a search box, a long label) spills over the page
 * beside it without widening the page, which `overflow` does not see. Hover fills and the current
 * link's highlight are the boxes of the links themselves, so they are covered by the links' edges.
 */
export async function spillsPast(column: Locator): Promise<string[]> {
  return column.evaluate((root) => {
    const edge = root.getBoundingClientRect().right;
    const spills: string[] = [];
    for (const el of root.querySelectorAll("*")) {
      const box = el.getBoundingClientRect();
      if (box.width === 0 && box.height === 0) continue;
      if (box.right > edge + 0.5 && spills.length < 8) {
        const cls =
          typeof el.className === "string" && el.className
            ? `.${el.className.trim().split(/\s+/).join(".")}`
            : "";
        const label = (el.textContent ?? "").trim().slice(0, 20);
        spills.push(
          `${el.tagName.toLowerCase()}${cls} "${label}" is ${Math.round((box.right - edge) * 10) / 10} px past the column`,
        );
      }
    }
    return spills;
  });
}

/** The page's overflow in px, and the elements whose right edge is past the window. */
export async function overflow(
  page: Page,
): Promise<{ by: number; culprits: string[] }> {
  return page.evaluate(() => {
    const root = document.documentElement;
    const width = root.clientWidth;
    const culprits: string[] = [];
    // Whatever sits inside a region that scrolls sideways on purpose (a wide table's wrapper) does
    // not widen the page, so it is not named.
    const scrollsInside = (el: Element): boolean => {
      for (
        let up = el.parentElement;
        up && up !== document.body;
        up = up.parentElement
      ) {
        const x = getComputedStyle(up).overflowX;
        if (x === "auto" || x === "scroll" || x === "hidden" || x === "clip") {
          return true;
        }
      }
      return false;
    };
    for (const el of document.body.querySelectorAll("*")) {
      const right = el.getBoundingClientRect().right;
      if (right > width + 0.5 && culprits.length < 8 && !scrollsInside(el)) {
        const id = el.id ? `#${el.id}` : "";
        const cls =
          typeof el.className === "string" && el.className
            ? `.${el.className.trim().split(/\s+/).join(".")}`
            : "";
        culprits.push(
          `${el.tagName.toLowerCase()}${id}${cls} right=${Math.round(right)}`,
        );
      }
    }
    return { by: root.scrollWidth - width, culprits };
  });
}

/**
 * Makes every user-supplied string in the API's GET answers (a host, a URL, a path, a repository
 * name) 120 characters longer, with no space to break at. Call it before the page loads.
 */
export async function lengthenUserStrings(page: Page): Promise<void> {
  const LONG = `-${"long".repeat(30)}`;
  const USER_STRINGS = new Set([
    "host",
    "url",
    "remote_url",
    "full_name",
    "path",
    "reason",
    "label",
    "title",
    "route",
  ]);

  function lengthened(value: unknown): unknown {
    if (Array.isArray(value)) return value.map(lengthened);
    if (value === null || typeof value !== "object") return value;
    return Object.fromEntries(
      Object.entries(value).map(([key, field]) => [
        key,
        typeof field === "string" && USER_STRINGS.has(key)
          ? `${field}${LONG}`
          : lengthened(field),
      ]),
    );
  }
  await page.route("**/api/**", async (rest) => {
    const wants = rest.request().headers()["accept"] ?? "";
    if (
      rest.request().method() !== "GET" ||
      wants.includes("text/event-stream")
    ) {
      return rest.continue();
    }
    // A failed fetch or parse lets the request through unchanged, so the page never hangs on it;
    // a request the page abandoned (it navigated away) has nothing left to answer.
    await (async () => {
      const response = await rest.fetch();
      const type = response.headers()["content-type"] ?? "";
      if (!type.includes("json")) return rest.fulfill({ response });
      const body: unknown = await response.json();
      return rest.fulfill({ response, json: lengthened(body) });
    })().catch(() => rest.continue().catch(() => undefined));
  });
}

/** The fixture scenario that has the data the page at `path` shows. */
export function scenarioFor(path: string): string {
  return pageAt(path).scenario ?? "lived-in";
}

/**
 * Waits until the page at `path` shows its data: no "Loading" text left in `#main`, and the
 * content its entry in `PAGES` names. `h1` shows before either, so a gate that reads boxes after
 * the heading alone reads the loading text of a page that fetches. `content: false` skips the
 * named content, for a run on a scenario that does not hold the page's data.
 */
export async function contentShown(
  page: Page,
  path: string,
  { content: expectContent = true }: { content?: boolean } = {},
): Promise<void> {
  const main = page.locator("#main");
  // Only what shows: a closed `<details>` on this-computer keeps a "Loading" line that is not on screen.
  await expect(main.getByText(/^Loading/).locator("visible=true")).toHaveCount(
    0,
  );
  const content = expectContent ? pageAt(path).content?.(main) : undefined;
  if (content) await expect(content.first()).toBeVisible();
}

/**
 * Opens the page at `path` and waits until it shows its data: the heading, then `contentShown`.
 * A gate that reads boxes, a scan or a height right after the heading reads the loading text.
 */
export async function openRoute(
  page: Page,
  path: string,
  options: { content?: boolean } = {},
): Promise<void> {
  await page.goto(path);
  await expect(page.locator("h1").first()).toBeVisible();
  await contentShown(page, path, options);
}

const EMPTY_READS = 5;
const EMPTY_GAP_MS = 100;

/**
 * Asserts that a read of what must be absent (CSP reports, overflow, moving elements, small
 * targets) stays `[]` over several reads once the page has settled. `expect.poll(...).toEqual([])`
 * passes on its first empty read, which is one read, and a violation that shows a moment later is
 * missed; this fails on the first non-empty read of the window instead.
 */
export async function staysEmpty(
  page: Page,
  read: () => Promise<readonly string[]>,
  message?: string,
): Promise<void> {
  await settled(page);
  for (let i = 0; i < EMPTY_READS; i++) {
    if (i > 0) await new Promise((r) => setTimeout(r, EMPTY_GAP_MS));
    // eslint-disable-next-line no-restricted-syntax -- absence read over a window of reads on a settled page, not a poll that ends at its first empty read
    expect(await read(), message).toEqual([]);
  }
}

/**
 * Records the writes (anything but GET and HEAD) the page sends to `/api/` paths that match
 * `path`, from now on. Install it before the step that must send nothing, and read it with
 * `staysEmpty(page, writes)` once the page shows the step was refused: a refusal the test can only
 * see on screen proves the dialog, not that nothing reached the server.
 */
export function watchWrites(page: Page, path: RegExp): () => string[] {
  const seen: string[] = [];
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (["GET", "HEAD"].includes(request.method())) return;
    if (url.pathname.startsWith("/api/") && path.test(url.pathname))
      seen.push(`${request.method()} ${url.pathname}`);
  });
  return () => [...seen];
}

/**
 * Asserts that a read of something that must not change keeps returning `expected` over several
 * reads once the page has settled: nothing was written, no second request, no reload. A poll that
 * ends at its first match passes on the one read taken before the write the test fears arrives.
 */
export async function staysEqual<T>(
  page: Page,
  read: () => Promise<T>,
  expected: T,
  message?: string,
): Promise<void> {
  await settled(page);
  for (let i = 0; i < EMPTY_READS; i++) {
    if (i > 0) await new Promise((r) => setTimeout(r, EMPTY_GAP_MS));
    // eslint-disable-next-line no-restricted-syntax -- a window of reads on a settled page, not a poll that ends at its first match
    expect((await read()) as unknown, message).toEqual(expected);
  }
}

/** `staysEqual` for a flag that must stay false (a rule that was not written, a dialog that did not open). */
export function staysFalse(
  page: Page,
  read: () => Promise<boolean>,
  message?: string,
): Promise<void> {
  return staysEqual(page, read, false, message);
}

/** A poll of one side of a locator's box (0 while it has none): a box read once can be the one before layout settles. */
export function boxSide(loc: Locator, side: "width" | "height") {
  return expect.poll(async () => (await loc.boundingBox())?.[side] ?? 0);
}

/** A poll of how far `inner` ends inside `outer` (negative when it sticks out, or while either has no box yet). */
export function insideBy(outer: Locator, inner: Locator, slack = 0) {
  return expect.poll(async () => {
    const edge = await outer.boundingBox();
    const box = await inner.boundingBox();
    return edge && box ? edge.x + edge.width + slack - (box.x + box.width) : -1;
  });
}

/**
 * `axeViolations` once, on a page that has settled. A scan is a check of one state and costs
 * seconds on a loaded host, so it is not repeated; the caller waits for the state first (a
 * heading, a dialog) and `settled` waits for fonts and animations.
 */
export async function expectNoAxeViolations(
  page: Page,
  message?: string,
): Promise<void> {
  await settled(page);
  // eslint-disable-next-line no-restricted-syntax -- absence: one scan of a settled state; a poll of a negative passes on its first read too
  expect(await axeViolations(page), message).toEqual([]);
}

/**
 * A walk through states with a scan at some of them, one test for each group of stops.
 *
 * A scan costs seconds on a loaded host, so a test that scans five states runs out of its 30 s
 * there. The walk stays whole (the clicks and page loads are cheap), but each test scans only its
 * group's stops: `scan(page, "stop")` at every stop of the walk, and `scan.done()` at the end.
 * A stop that no group names throws, and so does a group whose stops the walk never reached, so
 * a renamed or dropped stop cannot leave a state unscanned.
 */
export function axeStops(groups: readonly (readonly string[])[]) {
  const named = new Set(groups.flat());
  return {
    groups,
    scanner(group: readonly string[]) {
      const seen = new Set<string>();
      const scan = async (page: Page, stop: string): Promise<void> => {
        if (!named.has(stop))
          throw new Error(`the stop "${stop}" is in no axeStops group`);
        if (!group.includes(stop)) return;
        seen.add(stop);
        await expectNoAxeViolations(page, stop);
      };
      scan.done = (): void => {
        expect([...seen].sort(), "the stops the walk reached").toEqual(
          [...group].sort(),
        );
      };
      return scan;
    },
  };
}

export const test = base.extend({
  page: async ({ page, browserName }, use) => {
    await throttleCpu(page, browserName);
    await use(page);
  },
});
export { expect };

/** Opens the "..." menu of a table row and picks one item ("Delete rule: <rule>" and the like). */
export async function pickFromRowMenu(
  row: Locator,
  item: RegExp | string,
): Promise<void> {
  await row.getByRole("button", { name: /^More about/ }).click();
  await row.page().getByRole("menuitem", { name: item }).click();
}

/** A click or tap target is a control the user can point at; these are the ones that take input. */
const TARGETS =
  'a[href], button, input:not([type="hidden"]), select, textarea, summary, [role="button"], [role="tab"], [role="menuitem"], [role="switch"], [role="checkbox"], [role="radio"], [role="link"], [tabindex]:not([tabindex="-1"])';

/**
 * The visible targets smaller than 24 x 24 CSS px, as `selector WxH`. Left out, as WCAG 2.5.8 does:
 * a link inside a sentence, and a control that is not drawn (display none, the skip link until it
 * has focus). `ignore` is a selector of controls to skip. A checkbox or radio is measured as drawn, so the native 13 px box fails.
 */
export function smallTargets(
  page: Page,
  within = "body",
  ignore = "",
): Promise<string[]> {
  return page.evaluate(
    ([selector, scope, skip]) => {
      const MIN = 24;
      const small: string[] = [];
      const describe = (el: Element) => {
        const id = el.id ? `#${el.id}` : "";
        const name = (el.getAttribute("aria-label") ?? el.textContent ?? "")
          .trim()
          .replace(/\s+/g, " ")
          .slice(0, 30);
        return `${el.tagName.toLowerCase()}${id} "${name}"`;
      };
      for (const el of document.querySelectorAll(
        `:is(${scope}) :is(${selector})`,
      )) {
        if (skip && el.matches(skip)) continue;
        const style = getComputedStyle(el);
        if (style.display === "none" || style.visibility === "hidden") continue;
        const box = el.getBoundingClientRect();
        // Not drawn: a closed region, or the skip link's one-pixel clip.
        if (box.width <= 1 || box.height <= 1) continue;
        if (el.tagName === "A" && style.display === "inline") {
          const text = [...(el.parentElement?.childNodes ?? [])].some(
            (n) => n !== el && n.nodeType === 3 && (n.textContent ?? "").trim(),
          );
          if (text) continue;
        }
        if (box.width < MIN - 0.5 || box.height < MIN - 0.5)
          small.push(
            `${describe(el)} ${Math.round(box.width)}x${Math.round(box.height)}`,
          );
      }
      return small;
    },
    [TARGETS, within, ignore] as const,
  );
}

/** How long the page has to answer one question of a `watchPage` readout. */
const ANSWER_MS = 2_000;

/** The promise's value, or `null` when it has none within `ms` (a late rejection is dropped). */
function within<T>(promise: Promise<T>, ms: number): Promise<T | null> {
  promise.catch(() => undefined);
  return Promise.race([
    promise,
    new Promise<null>((done) => setTimeout(() => done(null), ms)),
  ]);
}

/** What `watchPage` tells about a page that stopped going on. */
export interface PageWatch {
  /** Whether the page answers and, if not, the stack its main thread runs; if so, whether its timers and frames fire and what `describe` reads. */
  readout(describe: () => unknown): Promise<string>;
}

/**
 * Watches a page so that a step that runs out of time can say what holds it. Call it while the
 * page still runs: on Chromium it enables the debugger now, because a main thread that never
 * returns can still be paused but no longer takes the command that enables the debugger. Changes
 * nothing the page does; a clock installed with `page.clock` runs the timers and frames it checks.
 */
export async function watchPage(page: Page): Promise<PageWatch> {
  const browser =
    page.context().browser()?.browserType().name() ?? "this browser";
  const cdp =
    browser === "chromium" ? await page.context().newCDPSession(page) : null;
  await cdp?.send("Debugger.enable");
  return {
    async readout(describe) {
      const read = await within(page.evaluate(describe), ANSWER_MS);
      if (read === null) {
        if (cdp === null)
          return `the page does not answer within ${ANSWER_MS} ms (${browser} has no debugger to say what it runs)`;
        const paused = new Promise<
          { functionName: string; url: string; line: number; column: number }[]
        >((done) =>
          cdp.once("Debugger.paused", (payload) =>
            done(
              payload.callFrames.map((f) => ({
                functionName: f.functionName,
                url: f.url,
                line: f.location.lineNumber + 1,
                column: (f.location.columnNumber ?? 0) + 1,
              })),
            ),
          ),
        );
        await cdp.send("Debugger.pause");
        const frames = await within(paused, ANSWER_MS);
        if (frames === null)
          return `the page does not answer within ${ANSWER_MS} ms, and its main thread did not pause either (the renderer itself is stuck)`;
        await cdp.send("Debugger.resume");
        const stack = frames
          .slice(0, 12)
          .map(
            (f) =>
              `${f.functionName || "(anonymous)"} ${f.url}:${f.line}:${f.column}`,
          )
          .join("\n    ");
        return `the page does not answer within ${ANSWER_MS} ms; its main thread is running:\n    ${stack}`;
      }
      const timer = await within(
        page.evaluate(
          () => new Promise((done) => setTimeout(() => done(true), 0)),
        ),
        ANSWER_MS,
      );
      const frame = await within(
        page.evaluate(
          () => new Promise((done) => requestAnimationFrame(() => done(true))),
        ),
        ANSWER_MS,
      );
      const fired = (ok: unknown) =>
        ok === true ? "fires" : `does not fire within ${ANSWER_MS} ms`;
      return `the page answers; setTimeout(0) ${fired(timer)}; requestAnimationFrame ${fired(frame)}; it reads ${JSON.stringify(read)}`;
    },
  };
}
