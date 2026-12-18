// SPDX-License-Identifier: AGPL-3.0-or-later
// The workspaces in the tray menu, in the real shell (Windows only): the tray icon is right-clicked
// with UI Automation (desktop.ps1 tray-entry) like a person does, a workspace's submenu is opened
// and an entry chosen. The shell runs on the in-memory fixture with `PUDDLE_APP_FIXTURE_TRAY=1`,
// which lists two made-up workspaces, `demo` (running) and `scratch` (stopped).
//
// What it shows: the submenu of a running workspace offers "Open editor", and choosing it reaches
// the shell's workspace action for `demo` (the fixture logs what it is asked; it runs no machine and
// opens no window); "Open page" of `scratch` takes the main window to /workspaces/scratch. What it
// does not show: an editor window opening (the fixture has no editor to open; the service call
// behind the entry is covered by unit tests over the in-memory service) and Start or Stop on a
// real workspace.
//
// Environment: PUDDLE_APP_EXE (a debug build with all features), CDP_PORT (default 9352). Plain
// Node 24, no packages.
import { spawn, spawnSync } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";
import { onChildEnd } from "./child-end.mjs";

const exe = process.env.PUDDLE_APP_EXE;
if (!exe) throw new Error("set PUDDLE_APP_EXE to the built puddle-app");
const port = Number(process.env.CDP_PORT ?? 9352);
const helper = fileURLToPath(new URL("./desktop.ps1", import.meta.url));

const failures = [];
function check(name, ok, detail = "") {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(name);
}

async function until(what, probe, within = 60_000) {
  const deadline = Date.now() + within;
  for (;;) {
    const value = await probe().catch(() => undefined);
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await sleep(250);
  }
}

function desktop(...args) {
  const run = spawnSync("pwsh", ["-NoProfile", "-File", helper, ...args], { encoding: "utf8", timeout: 120_000 });
  return { status: run.status, out: `${run.stdout ?? ""}${run.stderr ?? ""}`.trim() };
}

const app = spawn(exe, [], {
  stdio: ["ignore", "inherit", "pipe"],
  env: { ...process.env, PUDDLE_APP_FIXTURE: "1", PUDDLE_APP_FIXTURE_TRAY: "1", PUDDLE_APP_DEBUG_PORT: String(port) },
});
let appLog = "";
app.stderr.on("data", (chunk) => {
  appLog += chunk;
  process.stderr.write(chunk);
});
let exited = false;
const done = new Promise((resolve) =>
  onChildEnd(app, () => {
    exited = true;
    resolve();
  }),
);

let page;
try {
  const target = await until("the main window", async () => {
    if (exited) throw new Error("puddle-app exited early");
    const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    return list.find((t) => t.type === "page" && /^http:\/\/127\.0\.0\.1:\d+\//.test(t.url));
  });
  page = await connect(target.webSocketDebuggerUrl);
  await until("the first document", async () => (await page.evaluate("document.readyState")) === "complete");
  // The menu is filled from the list a moment after the icon is made.
  await sleep(2000);

  const editor = desktop("tray-entry", "demo - running", "Open editor", "2", "0", "0");
  check("the tray menu offers Open editor for the running workspace", editor.status === 0 && editor.out.includes("entry chosen"), editor.out);
  const asked = await until("the shell to be asked to open the editor", async () =>
    appLog.split("\n").some((line) => line.includes("fixture tray: chosen") && line.includes("workspace=demo") && line.includes("Open editor")),
  10_000).catch(() => false);
  check("choosing Open editor reaches the workspace action for demo", asked);

  const stopped = desktop("tray-entry", "scratch - stopped", "Open page", "2", "1", "0");
  check("the tray menu offers Open page for the stopped workspace", stopped.status === 0 && stopped.out.includes("entry chosen"), stopped.out);
  const there = await until("the main window to show the workspace", async () => (await page.evaluate("location.pathname")) === "/workspaces/scratch", 15_000).catch(
    () => false,
  );
  check("Open page takes the main window to the workspace's page", there, String(await page.evaluate("location.href").catch(() => "")));
  check("the program runs on", !exited);
} catch (err) {
  check("the tray test ran to the end", false, String(err?.stack ?? err));
} finally {
  page?.close();
  if (!exited) spawnSync("taskkill", ["/PID", String(app.pid), "/T", "/F"], { stdio: "ignore" });
  await Promise.race([done, sleep(5000)]);
}

if (failures.length > 0) {
  console.error(`\n${failures.length} check(s) failed: ${failures.join("; ")}`);
  process.exit(1);
}
console.log("\ntray test passed");
process.exit(0);
