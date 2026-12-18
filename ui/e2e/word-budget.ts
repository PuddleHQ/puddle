// SPDX-License-Identifier: AGPL-3.0-or-later
// The word budget of a page: the helper words it shows may not grow back after the text cuts.
// `word-budget.json` holds, per page of `PAGES`, the helper words measured at 1280 x 800 in the
// page's fixture scenario. `word-budget.spec.ts` measures; this file decides, so the decision is
// tested without a browser (`scripts/word-budget.test.ts`).

/**
 * A page may exceed its budget by this share of the budget or by `SLACK_WORDS`, the larger. A page
 * budgeted `SMALL_BUDGET` words or fewer gets `SMALL_SLACK_WORDS` instead (none at a budget of 0),
 * so a near-empty page cannot take a whole new hint line unnoticed.
 */
export const SLACK_SHARE = 0.1;
export const SLACK_WORDS = 5;
export const SMALL_BUDGET = 10;
export const SMALL_SLACK_WORDS = 2;

/** The most helper words a page may show with `budget` in the file. */
export function limitFor(budget: number): number {
  if (budget === 0) return 0;
  if (budget <= SMALL_BUDGET) return budget + SMALL_SLACK_WORDS;
  return budget + Math.max(Math.floor(budget * SLACK_SHARE), SLACK_WORDS);
}

/**
 * The failure for one page, or `undefined` when it is within budget. A page with no entry fails:
 * a new page is budgeted when it is added.
 */
export function verdict(
  page: string,
  measured: number,
  budgets: Readonly<Record<string, number>>,
): string | undefined {
  const budget = budgets[page];
  if (budget === undefined)
    return `${page} has no entry in ui/e2e/word-budget.json (measured ${measured} helper words); add one (docs/ui-copy.md)`;
  const limit = limitFor(budget);
  if (measured > limit)
    return `${page} shows ${measured} helper words, over its budget of ${budget} (limit ${limit}); cut the text, as docs/ui-copy.md says, rather than raise the budget`;
  return undefined;
}

/** The entries of the file that name no page of the app: a removed page leaves its budget behind. */
export function staleEntries(
  pages: readonly string[],
  budgets: Readonly<Record<string, number>>,
): string[] {
  return Object.keys(budgets).filter((p) => !pages.includes(p));
}
