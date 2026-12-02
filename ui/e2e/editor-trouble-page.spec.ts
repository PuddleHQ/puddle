// SPDX-License-Identifier: AGPL-3.0-or-later
// The page a window shows while the editor is not up yet must reload by itself. The real front
// (puddle-front's `trouble_page` example) answers `a.localhost` with it; the editor behind comes up
// later, and the same tab must then show the editor with no click. The page's own policy sandboxes
// it, which stops a `meta` refresh, so this needs a browser: the header test in `front.rs` cannot
// see a reload.
import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { resolve } from "node:path";
import { expect, test } from "@playwright/test";

const cargo = process.env["PUDDLE_CARGO"] ?? "cargo";
const root = resolve(import.meta.dirname, "..", "..");
const args = [
  "--quiet",
  "--locked",
  "-p",
  "puddle-front",
  "--example",
  "trouble_page",
];

let front: ChildProcess | undefined;
let port = 0;

const nextLine = (child: ChildProcess): Promise<string> =>
  new Promise((done, fail) => {
    const out = child.stdout;
    if (!out) {
      fail(new Error("no stdout"));
      return;
    }
    out.setEncoding("utf8");
    out.once("data", (chunk: string) => done(chunk.trim()));
    child.once("exit", () => fail(new Error("the front exited")));
  });

test.beforeAll(async () => {
  test.setTimeout(600_000);
  execFileSync(cargo, ["build", ...args], { cwd: root, stdio: "inherit" });
  front = spawn(cargo, ["run", ...args], {
    cwd: root,
    stdio: ["pipe", "pipe", "inherit"],
  });
  port = Number(await nextLine(front));
});

test.afterAll(() => {
  front?.kill();
});

test("the editor start page reloads on its own and shows the editor once it is up", async ({
  page,
  browserName,
}) => {
  // skip-ok: a platform fact, the reason is the message below
  test.skip(
    browserName === "webkit",
    "WebKit on Linux does not resolve <name>.localhost to the loopback",
  );
  await page.goto(`http://a.localhost:${port}/`);
  await expect(
    page.getByRole("heading", { name: "The editor is starting" }),
  ).toBeVisible();

  const up = nextLine(front as ChildProcess);
  (front as ChildProcess).stdin?.write("up\n");
  await expect(up).resolves.toBe("up");

  // The page tries again every 3 s; the limit leaves room for two tries.
  await expect(
    page.getByRole("heading", { name: "The editor is up" }),
  ).toBeVisible({ timeout: 10_000 });
});
