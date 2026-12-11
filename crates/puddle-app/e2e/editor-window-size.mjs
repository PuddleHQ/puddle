// SPDX-License-Identifier: AGPL-3.0-or-later
// The size every editor window opens at (WebView2, so Windows only): the shell opens a workspace window on a
// page this script serves from `probe.localhost`, standing in for a workspace's editor, and the script resizes it,
// closes it the way the close button does and starts the app again over the same data folder. Driven over WebView2's
// DevTools Protocol like sandbox-window.mjs, plain Node 24, no packages.
//
// What it shows, one app run each:
//   1. a new data folder opens the window at the default 1400 by 900 (logical pixels, so DevTools' inner size);
//   2. a window resized to 800 by 600 and closed leaves `editor-window.json` with that size, and the next run opens at it;
//   3. a window maximized and closed is maximized again on the next run, and its size from before is kept;
//   4. a saved size larger than the screen opens no larger than the screen (the file is written with 20000 by 20000).
//
// Environment: PUDDLE_APP_EXE (a debug build with all features: the in-memory fixture backend), CDP_PORT (default 9336).
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { connect } from "./cdp.mjs";
import { onChildEnd } from "./child-end.mjs";

const exe = process.env.PUDDLE_APP_EXE;
if (!exe) throw new Error("set PUDDLE_APP_EXE to the built puddle-app");
const cdpPort = Number(process.env.CDP_PORT ?? 9336);
const here = dirname(fileURLToPath(import.meta.url));

const failures = [];
function check(name, ok, detail = "") {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(name);
}

const server = createServer((_req, res) => {
  res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
  res.end("<!doctype html><title>probe</title><body>probe</body>");
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const sitePort = server.address().port;
const origin = `http://probe.localhost:${sitePort}`;
const probePage = `${origin}/probe.html`;

const scratch = mkdtempSync(join(tmpdir(), "puddle-editor-size-"));
const sizeFile = join(scratch, "data", "webview", "editor-window.json");
const saved = () => (existsSync(sizeFile) ? JSON.parse(readFileSync(sizeFile, "utf8")) : null);

// One run of the app over the same data folder: `during(page)` drives the window, then the app is ended.
async function run(label, during) {
  const app = spawn(exe, [], {
    stdio: ["ignore", "inherit", "inherit"],
    env: {
      ...process.env,
      PUDDLE_APP_FIXTURE: "1",
      PUDDLE_APP_DATA_DIR: join(scratch, "data"),
      PUDDLE_APP_SANDBOX_PROBE: probePage,
      PUDDLE_APP_SANDBOX_DEBUG_PORT: String(cdpPort),
    },
  });
  let exited = false;
  onChildEnd(app, () => {
    exited = true;
  });
  let page;
  try {
    let target;
    for (let i = 0; i < 150 && !target; i++) {
      if (exited) throw new Error("puddle-app exited early");
      const list = await fetch(`http://127.0.0.1:${cdpPort}/json/list`).then((r) => r.json(), () => []);
      target = list.find((t) => t.type === "page" && t.url.startsWith(probePage));
      if (!target) await sleep(400);
    }
    if (!target) throw new Error("the workspace window did not open");
    page = await connect(target.webSocketDebuggerUrl);
    await during(page);
  } catch (err) {
    check(`${label}: ran to the end`, false, String(err?.stack ?? err));
  } finally {
    page?.close();
    if (!exited) spawnSync("taskkill", ["/PID", String(app.pid), "/T", "/F"], { stdio: "ignore" });
    await sleep(1500);
  }
}

const inner = (page) => page.evaluate(`({ w: window.innerWidth, h: window.innerHeight, sw: screen.availWidth, sh: screen.availHeight })`);
const close = () =>
  spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(here, "window-close.ps1"), "-Title", "^probe - "], { encoding: "utf8" });
// A real size change of the window itself (the DevTools Protocol's window bounds only change the page's view).
async function setBounds(args) {
  const r = spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(here, "window-bounds.ps1"), "-Title", "^probe - ", ...args], { encoding: "utf8" });
  console.log(`     window-bounds ${args.join(" ")}: ${r.stdout.trim()}`);
  await sleep(1500);
}
async function until(what, predicate) {
  for (let i = 0; i < 40; i++) {
    if (predicate()) return true;
    await sleep(250);
  }
  console.log(`     gave up waiting for ${what}`);
  return false;
}

try {
  let sized;
  await run("first run", async (page) => {
    const s = await inner(page);
    check("a new data folder opens the window at 1400 by 900 (or the screen when smaller)", s.w === Math.min(1400, s.sw) && Math.abs(s.h - Math.min(900, s.sh)) <= 60, JSON.stringify(s));
    await setBounds(["-Width", "800", "-Height", "600"]);
    sized = await inner(page);
    check("the window took the new size", Math.abs(sized.w - 800) <= 40 && Math.abs(sized.h - 600) <= 100, JSON.stringify(sized));
    close();
    await until("the size file", () => saved() !== null);
    const file = saved();
    check("closing the window kept its size", file !== null && !file.maximized && Math.abs(file.width - sized.w) <= 2 && Math.abs(file.height - sized.h) <= 2, JSON.stringify(file));
  });

  await run("second run", async (page) => {
    const s = await inner(page);
    check("the next run opens the window at the kept size", Math.abs(s.w - sized.w) <= 2 && Math.abs(s.h - sized.h) <= 2, `${JSON.stringify(s)} against ${JSON.stringify(sized)}`);
    await setBounds(["-Maximize"]);
    close();
    await until("the maximized flag", () => saved()?.maximized === true);
    const file = saved();
    check("a maximized window keeps the flag and the size from before", file?.maximized === true && Math.abs(file.width - sized.w) <= 2, JSON.stringify(file));
  });

  await run("third run", async (page) => {
    const s = await inner(page);
    check("a window maximized when it closed opens maximized", s.w >= s.sw - 20 && s.h >= s.sh - 120, JSON.stringify(s));
  });

  mkdirSync(dirname(sizeFile), { recursive: true });
  writeFileSync(sizeFile, JSON.stringify({ width: 20000, height: 20000, maximized: false }));
  await run("oversized run", async (page) => {
    const s = await inner(page);
    check("a saved size larger than the screen opens no larger than the screen", s.w <= s.sw + 20 && s.h <= s.sh + 20, JSON.stringify(s));
  });
} finally {
  server.close();
  try {
    rmSync(scratch, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
  } catch (err) {
    console.log(`note: could not remove ${scratch}: ${err.code ?? err}`);
  }
}

if (failures.length > 0) {
  console.error(`\n${failures.length} check(s) failed: ${failures.join("; ")}`);
  process.exit(1);
}
console.log("\neditor window size test passed");
process.exit(0);
