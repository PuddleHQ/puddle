// SPDX-License-Identifier: AGPL-3.0-or-later

// A component never styles a bare form control. Fields, dropdowns, text boxes, ticks, radios and
// buttons take their look from src/lib/theme/controls.css (and base.css), so a screen that writes
// `input { ... }`, `.row select { ... }` or `:global(.x textarea)` is a second copy that drifts
// (about 30 files had their own, and the ones that had none showed the browser's raw grey control). Layout of a control (a width, a flex share) goes on a class
// in the component or a shared utility class from controls.css, never on the element name.
// ui/scripts/controls-lint.test.ts proves the rule fires on the old code and passes the fix.
const CONTROLS = ["input", "select", "textarea", "button"];

/**
 * Splits at `separator` where it sits outside every pair of parentheses, so the comma in
 * `:is(input, select)` does not end the selector.
 * @param {string} text
 * @param {RegExp} separator one character
 */
function splitTopLevel(text, separator) {
  const parts = [""];
  let depth = 0;
  for (const ch of text) {
    if (ch === "(") depth += 1;
    if (ch === ")") depth = Math.max(0, depth - 1);
    if (depth === 0 && separator.test(ch)) {
      if (parts[parts.length - 1] !== "") parts.push("");
    } else parts[parts.length - 1] += ch;
  }
  return parts.filter((p) => p !== "");
}

/**
 * The control tags a selector's last compound can match: its own leading tag (any case) and
 * the alternatives inside `:is(...)` and `:where(...)`. `:not(...)` names what it leaves out,
 * so it adds none.
 * @param {string} selector
 * @returns {string[]}
 */
function lastCompoundTags(selector) {
  const unwrapped = selector.replace(/:global\(([^)]*)\)/g, "$1").trim();
  const last = splitTopLevel(unwrapped, /[\s>+~]/).pop() ?? "";
  /** @type {string[]} */
  const tags = [];
  const own = /^([a-zA-Z]+)(?![\w-])/.exec(last)?.[1];
  if (own) tags.push(own.toLowerCase());
  for (const match of last.matchAll(/:(?:is|where)\(/g)) {
    let depth = 1;
    let end = match.index + match[0].length;
    while (end < last.length && depth > 0) {
      if (last[end] === "(") depth += 1;
      if (last[end] === ")") depth -= 1;
      end += 1;
    }
    const inner = last.slice(match.index + match[0].length, end - 1);
    for (const alternative of splitTopLevel(inner, /,/))
      tags.push(...lastCompoundTags(alternative));
  }
  return tags.filter((t) => CONTROLS.includes(t));
}

/**
 * Selectors in a stylesheet whose last compound is a bare control tag.
 * @param {string} css
 */
export function bareControlSelectors(css) {
  /** @type {{ selector: string, tag: string, line: number }[]} */
  const found = [];
  const stripped = css.replace(/\/\*[\s\S]*?\*\//g, (/** @type {string} */ m) =>
    m.replace(/[^\n]/g, " "),
  );
  for (const rule of stripped.matchAll(/([^{}]+)\{/g)) {
    const prelude = (rule[1] ?? "").trim();
    if (prelude.startsWith("@")) continue;
    for (const selector of splitTopLevel(prelude, /,/)) {
      const tag = lastCompoundTags(selector)[0];
      if (tag) {
        const lead =
          (rule[1] ?? "").length - (rule[1] ?? "").trimStart().length;
        const before = stripped.slice(0, rule.index + lead);
        found.push({
          selector: selector.trim(),
          tag,
          line: before.split("\n").length,
        });
      }
    }
  }
  return found;
}

/** @type {import("eslint").Rule.RuleModule} */
const rule = {
  meta: {
    type: "problem",
    schema: [],
    messages: {
      bare: "`{{selector}}` styles a bare {{tag}}. Controls are styled once in src/lib/theme/controls.css; give this element a class for layout (for example `.input-fill`, `.input-wide`, or your own class) and select the class.",
    },
  },
  create(context) {
    return {
      /** @param {any} node */
      SvelteStyleElement(node) {
        const css = node.children
          .map((/** @type {{ value?: string }} */ c) => c.value ?? "")
          .join("");
        const startLine = node.loc.start.line;
        for (const { selector, tag, line } of bareControlSelectors(css)) {
          context.report({
            loc: { line: startLine + line - 1, column: 0 },
            messageId: "bare",
            data: { selector, tag },
          });
        }
      },
    };
  },
};

/** @type {import("eslint").Linter.Config} */
export const noBareControls = {
  files: ["**/*.svelte"],
  plugins: { forms: { rules: { "no-bare-controls": rule } } },
  rules: { "forms/no-bare-controls": "error" },
};
