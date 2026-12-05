// SPDX-License-Identifier: AGPL-3.0-or-later
import js from "@eslint/js";
import svelte from "eslint-plugin-svelte";
import globals from "globals";
import ts from "typescript-eslint";
import { e2eExpectAwait } from "./eslint.e2e.js";
import { noBareControls } from "./eslint.controls.js";

export default ts.config(
  {
    ignores: [
      "build/",
      ".svelte-kit/",
      "coverage/",
      "node_modules/",
      "playwright-report/",
      "test-results/",
      "src/lib/api/schema.d.ts",
    ],
  },
  js.configs.recommended,
  ...ts.configs.recommended,
  ...svelte.configs.recommended,
  {
    languageOptions: { globals: { ...globals.browser, ...globals.node } },
  },
  {
    files: ["**/*.svelte", "**/*.svelte.ts"],
    languageOptions: {
      parserOptions: { parser: ts.parser, extraFileExtensions: [".svelte"] },
    },
  },
  {
    // Strict where mistakes hurt: no unused anything.
    rules: {
      "@typescript-eslint/no-unused-vars": [
        "error",
        { argsIgnorePattern: "^_", varsIgnorePattern: "^_" },
      ],
      "no-console": ["error", { allow: ["warn", "error"] }],
    },
  },
  {
    // The app is a static SPA served from the site root and never sets `paths.base`, so resolve()
    // would return its input unchanged. eslint-plugin-svelte 3.23.1 turned this rule on for SvelteKit 3.
    // Turn it back on if the UI is ever served from a sub-path.
    rules: { "svelte/no-navigation-without-resolve": "off" },
  },
  {
    // A missing `await` on a Playwright web-first assertion (`expect(locator).toBeVisible()`) passes without
    // checking anything. Type-aware, so only the TypeScript that Playwright and the tools run: `src` has
    // hundreds of deliberate `void`-less calls to count first.
    files: ["e2e/**/*.ts", "scripts/**/*.ts", "tools/**/*.ts"],
    languageOptions: {
      parserOptions: {
        projectService: true,
        tsconfigRootDir: import.meta.dirname,
      },
    },
    rules: { "@typescript-eslint/no-floating-promises": "error" },
  },
  e2eExpectAwait,
  noBareControls,
  {
    files: ["scripts/**", "tools/**", "*.config.*"],
    rules: { "no-console": "off" },
  },
);
