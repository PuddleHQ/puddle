// SPDX-License-Identifier: AGPL-3.0-or-later

// `expect(await read)` and `expect((await read).field)` assert a page value once, before the page has settled, which is how a spec
// passes on an idle machine and fails on a loaded one. ui/scripts/flake-eslint.test.ts proves the
// selector fires on the original code; ui/scripts/expect-poll-codemod.ts converts a site. It lives in its
// own file so that test loads this block and a parser, not the whole config (TypeScript, the Svelte
// compiler and every plugin: about two thirds of the load time).
// Two more forms of the same single read, which a selector cannot see because they need the binding of a name or the shape of
// a whole matcher chain:
//   const x = await read(); expect(x).toBe(1);        the value is read once, a statement earlier
//   await expect.poll(read).toBe(false);              a poll that ends at its first match passes on the one read before the
//                                                     write it fears arrives (`toEqual([])` too)
// A poll that waits for a removal (the row is gone, the rule is deleted) ends in the same matcher on purpose: say so in a disable.
const WEB_FIRST =
  /^(toBe(Attached|Checked|Disabled|Editable|Empty|Enabled|Focused|Hidden|InViewport|Visible|OK)|toContainText|toHave(AccessibleDescription|AccessibleName|Attribute|Class|Count|CSS|Id|JSProperty|Text|Value|Values|Title|URL|Screenshot)|toMatchAriaSnapshot)$/;

/** The matcher names of `expect(...).not.toX(...)`, outermost last: ["not", "toX"]. */
/** @param {any} expectCall */
function matcherChain(expectCall) {
  const names = [];
  let node = expectCall;
  while (
    node.parent?.type === "MemberExpression" &&
    node.parent.object === node
  ) {
    names.push(node.parent.property.name);
    node =
      node.parent.parent?.type === "CallExpression"
        ? node.parent.parent
        : node.parent;
  }
  return names;
}

/** \`false\` or \`[]\`: what a poll reads when nothing happened (a rule not written, a list still empty). */
/** @param {any} node */
function isNothingYet(node) {
  return (
    (node?.type === "Literal" && node.value === false) ||
    (node?.type === "ArrayExpression" && node.elements.length === 0)
  );
}

/** @type {import("eslint").Rule.RuleModule} */
const awaitedRead = {
  meta: { type: "problem", schema: [], messages: {} },
  create(context) {
    return {
      // expect(x) where `const x = await ...` and the matcher is not a web-first one.
      /** @param {any} node */
      "CallExpression[callee.name='expect']"(node) {
        const arg = node.arguments[0];
        if (arg?.type !== "Identifier") return;
        const chain = matcherChain(node);
        const matcher = chain
          .filter((n) => n !== "not" && n !== "resolves" && n !== "rejects")
          .at(0);
        if (!matcher || WEB_FIRST.test(matcher)) return;
        /** @type {import("eslint").Scope.Scope | null} */
        let scope = context.sourceCode.getScope(node);
        while (scope && !scope.set.has(arg.name)) scope = scope.upper;
        const def = scope?.set.get(arg.name)?.defs[0];
        if (
          def?.type === "Variable" &&
          def.node.id.type === "Identifier" &&
          def.node.init?.type === "AwaitExpression"
        ) {
          context.report({
            node,
            message:
              "expect(x) of a value read with `const x = await ...` asserts it once, before the page has settled. Use a web-first assertion or await expect.poll(() => read); for something that must be absent use staysEmpty / staysFalse / staysEqual from support.ts. A deliberate one-shot (data held)? eslint-disable-next-line e2e/awaited-read -- <why>",
          });
        }
      },
      // await expect.poll(...).toBe(false) and toEqual([]): an absence read at its first match.
      /** @param {any} node */
      "CallExpression[callee.type='MemberExpression']"(node) {
        const pollCall = node.callee.object;
        if (
          pollCall.type !== "CallExpression" ||
          pollCall.callee.type !== "MemberExpression" ||
          pollCall.callee.object.name !== "expect" ||
          pollCall.callee.property.name !== "poll"
        ) {
          return;
        }
        const name = node.callee.property.name;
        if (!(
          (name === "toBe" || name === "toEqual") &&
          isNothingYet(node.arguments[0])
        )) {
          return;
        }
        context.report({
          node,
          message:
            "expect.poll(...) for an absence ends at its first match, which is also the one read taken before a write could arrive. If the test is that nothing happens, use staysEmpty / staysFalse / staysEqual from support.ts. If it waits for something to go away (a row, a rule), say so: eslint-disable-next-line e2e/awaited-read -- waits for the removal",
        });
      },
    };
  },
};

/** @type {import("eslint").Linter.Config} */
export const e2eExpectAwait = {
  files: ["e2e/**/*.ts"],
  plugins: { e2e: { rules: { "awaited-read": awaitedRead } } },
  rules: {
    "e2e/awaited-read": "error",
    "no-restricted-syntax": [
      "error",
      {
        selector:
          "CallExpression[callee.name='expect'] > .arguments:not(:function):matches(AwaitExpression, :has(AwaitExpression))",
        message:
          "expect(await ...) or expect((await ...).x) reads the page once, before it settles. Use a web-first assertion (await expect(locator).toHaveText(...)) or await expect.poll(() => read). For something that must be absent, expect.poll passes on its first empty read too: use staysEmpty(page, read) or expectNoAxeViolations(page) from support.ts. A deliberate one-shot (data held)? eslint-disable-next-line no-restricted-syntax -- <why>",
      },
    ],
  },
};
