// SPDX-License-Identifier: AGPL-3.0-or-later
// The window widths a layout is designed and checked at (docs/ui-layout.md), and the helper that
// shows a page at each of them: a screenshot per width and the box sizes the layout rules speak of.
import type { Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { overflow, settled } from "./support.ts";

/** A small laptop, a common laptop, a desktop monitor, a large monitor and an ultrawide one. */
export const WIDTHS = [
  { width: 1024, height: 768 },
  { width: 1280, height: 800 },
  { width: 1920, height: 1080 },
  { width: 2560, height: 1440 },
  { width: 3440, height: 1440 },
] as const;

/** What `boxes` reads from the page under `#main` (all px). */
export interface Boxes {
  window: number;
  /** The width of `<main>` and the right edge of the rightmost text or control in it. */
  main: number;
  inkRight: number;
  /** How far the page scrolls sideways; 0 or less when it does not. */
  overflow: number;
  /** The widest paragraph, in characters of its own font (a reading line is 45 to 90). */
  longestLine: { ch: number; text: string } | null;
  /** Each table: its width, and per column the cell width and the widest content in it. */
  tables: {
    name: string;
    width: number;
    columns: { head: string; width: number; ink: number }[];
  }[];
  /** Boxes with a border and a radius (cards and panels), the widest first. */
  cards: { name: string; width: number; ink: number }[];
  /** The widest text input or select. */
  widestField: { name: string; width: number } | null;
}

/** The box sizes the layout rules are about, read from the page as it stands. */
export async function boxes(page: Page): Promise<Boxes> {
  const by = (await overflow(page)).by;
  const read = await page.evaluate(() => {
    const main = document.querySelector("main") ?? document.body;
    const short = (s: string | null | undefined) =>
      (s ?? "").replace(/\s+/g, " ").trim().slice(0, 40);
    const nameOf = (el: Element) =>
      short(
        el.getAttribute("aria-label") ??
          (el.getAttribute("aria-labelledby")
            ? document.getElementById(el.getAttribute("aria-labelledby")!)
                ?.textContent
            : undefined) ??
          el.querySelector("h1,h2,h3,h4,caption,legend")?.textContent ??
          `${el.tagName.toLowerCase()}.${el.className}`,
      );
    // The width of what is drawn inside a box: its text and its controls, not its padding.
    const inkOf = (el: Element): { left: number; right: number } => {
      let left = Infinity;
      let right = -Infinity;
      const walk = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      const range = document.createRange();
      for (let n = walk.nextNode(); n; n = walk.nextNode()) {
        if (!n.textContent?.trim()) continue;
        range.selectNodeContents(n);
        for (const r of range.getClientRects()) {
          if (r.width === 0) continue;
          left = Math.min(left, r.left);
          right = Math.max(right, r.right);
        }
      }
      for (const c of el.querySelectorAll(
        "input,select,textarea,button,svg,img",
      )) {
        const r = c.getBoundingClientRect();
        if (r.width === 0) continue;
        left = Math.min(left, r.left);
        right = Math.max(right, r.right);
      }
      return { left, right };
    };
    const inkWidth = (el: Element) => {
      const ink = inkOf(el);
      return ink.right > ink.left ? Math.round(ink.right - ink.left) : 0;
    };

    let longestLine: { ch: number; text: string } | null = null;
    for (const p of main.querySelectorAll("p, li, dd, td, label, .hint")) {
      if (p.querySelector("p, li, dd, td, table, input, select, textarea"))
        continue;
      const style = getComputedStyle(p);
      const range = document.createRange();
      range.selectNodeContents(p);
      const widest = Math.max(
        0,
        ...Array.from(range.getClientRects(), (r) => r.width),
      );
      // "0" is about 0.55 em in Inter and 0.6 em in the monospace face; 0.55 is close enough to
      // tell a 70 character line from a 200 character one.
      const ch = Math.round(widest / (parseFloat(style.fontSize) * 0.55));
      if (!longestLine || ch > longestLine.ch)
        longestLine = { ch, text: short(p.textContent) };
    }

    const tables = Array.from(main.querySelectorAll("table"), (table) => {
      const heads = Array.from(table.querySelectorAll("thead th"));
      const rows = Array.from(table.querySelectorAll("tbody tr")).slice(0, 40);
      const count = Math.max(
        heads.length,
        ...rows.map((r) => r.children.length),
      );
      const columns = [];
      for (let i = 0; i < count; i++) {
        const cells = [heads[i], ...rows.map((r) => r.children[i])].filter(
          (c): c is Element => c !== undefined,
        );
        columns.push({
          head: short(heads[i]?.textContent),
          width: Math.round(
            Math.max(0, ...cells.map((c) => c.getBoundingClientRect().width)),
          ),
          ink: Math.max(0, ...cells.map(inkWidth)),
        });
      }
      return {
        name: nameOf(table),
        width: Math.round(table.getBoundingClientRect().width),
        columns,
      };
    });

    const cards = [];
    for (const el of main.querySelectorAll(
      "section, article, aside, li, div, fieldset, form, details",
    )) {
      const style = getComputedStyle(el);
      const rect = el.getBoundingClientRect();
      if (
        rect.width < 120 ||
        rect.height < 40 ||
        style.borderTopStyle === "none" ||
        parseFloat(style.borderTopWidth) === 0 ||
        style.borderLeftStyle === "none" ||
        parseFloat(style.borderTopLeftRadius) === 0
      )
        continue;
      cards.push({
        name: nameOf(el),
        width: Math.round(rect.width),
        ink: inkWidth(el),
      });
    }
    cards.sort((a, b) => b.width - a.width);

    let widestField: { name: string; width: number } | null = null;
    for (const field of main.querySelectorAll(
      "input:not([type=checkbox]):not([type=radio]):not([type=color]), select, textarea",
    )) {
      const width = Math.round(field.getBoundingClientRect().width);
      if (!widestField || width > widestField.width)
        widestField = {
          name: short(
            field.getAttribute("aria-label") ??
              (field as HTMLInputElement).labels?.[0]?.textContent ??
              field.getAttribute("name") ??
              field.tagName,
          ),
          width,
        };
    }

    const mainRect = main.getBoundingClientRect();
    return {
      window: document.documentElement.clientWidth,
      main: Math.round(mainRect.width),
      inkRight: Math.round(inkOf(main).right),
      longestLine,
      tables,
      cards: cards.slice(0, 6),
      widestField,
    };
  });
  return { ...read, overflow: by };
}

/**
 * Shows the page at each of `WIDTHS`: saves `<dir>/<name>-<width>.jpg` and returns the box sizes
 * per width. The page stays loaded, as a window that is dragged wider; `ready` runs after each
 * resize, for a page that must show something again (an open dialog).
 */
export async function atEachWidth(
  page: Page,
  dir: string,
  name: string,
  ready: () => Promise<void> = async () => {},
): Promise<Record<number, Boxes>> {
  mkdirSync(dir, { recursive: true });
  const read: Record<number, Boxes> = {};
  for (const size of WIDTHS) {
    await page.setViewportSize(size);
    await settled(page);
    await ready();
    read[size.width] = await boxes(page);
    await page.screenshot({
      path: join(dir, `${name}-${size.width}.jpg`),
      type: "jpeg",
      quality: 70,
    });
  }
  return read;
}
