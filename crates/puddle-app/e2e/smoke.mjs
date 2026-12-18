// SPDX-License-Identifier: AGPL-3.0-or-later
// Smoke test of the real shell: starts `puddle-app` with WebView2's remote-debugging port
// open and checks, over the Chrome DevTools Protocol, that the main window shows the SPA served
// by the in-process backend, that the page holds the API token, and that it can call no Tauri
// command. WebView2 (Windows) only: WebKitGTK has no DevTools Protocol (Linux needs WebKitWebDriver,
// see the brief's follow-ups). Plain Node 24, no npm packages.
//
// Two backends (SMOKE_BACKEND):
// - `fixture` (default): the in-memory fixture (a debug build with the `fixture` feature); the
//   fixture's seeded pending request must show in the sidebar.
// - `host`: the Puddle host, with the runtime folder beside the program (`runtime\msb.exe` and
//   `libkrunfw.dll`) and a fresh data folder; the system check must answer, closing the window hides
//   it in the tray, and with "quit" chosen in Settings closing it must run the quit sequence and end
//   the program by itself.
//
// Environment: PUDDLE_APP_EXE (the built shell), CDP_PORT (default 9333), SMOKE_BACKEND.
// tauri-driver + msedgedriver was tried first and failed with "DevToolsActivePort file doesn't
// exist" on windows-2025 ; driving WebView2 over the DevTools Protocol works without either driver.
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { onChildEnd } from "./child-end.mjs";

const exe = process.env.PUDDLE_APP_EXE;
if (!exe) throw new Error("set PUDDLE_APP_EXE to the built puddle-app");
const port = Number(process.env.CDP_PORT ?? 9333);
const backend = process.env.SMOKE_BACKEND ?? "fixture";
if (!["fixture", "host"].includes(backend)) throw new Error(`SMOKE_BACKEND must be fixture or host, not ${backend}`);

const env = { ...process.env, PUDDLE_APP_DEBUG_PORT: String(port) };
let scratch;
if (backend === "fixture") {
  env.PUDDLE_APP_FIXTURE = "1";
} else {
  scratch = mkdtempSync(join(tmpdir(), "puddle-smoke-"));
  env.PUDDLE_APP_DATA_DIR = join(scratch, "data");
  // No machine boots in this test, so the guest agent only has to exist.
  env.PUDDLE_AGENT_BIN = join(scratch, "puddle-agent");
  writeFileSync(env.PUDDLE_AGENT_BIN, "stand-in agent\n");
}
console.log(`backend: ${backend}`);

const app = spawn(exe, [], { stdio: ["ignore", "inherit", "pipe"], env });
let appLog = "";
app.stderr.on("data", (chunk) => {
  appLog += chunk;
  process.stderr.write(chunk);
});
let appExited = false;
let appExitCode;
const exited = new Promise((resolve) =>
  onChildEnd(app, (code) => {
    appExited = true;
    appExitCode = code;
    console.log(`puddle-app exited (${code})`);
    resolve();
  }),
);

const failures = [];
function check(name, ok, detail = "") {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(name);
}

let lastSeen = "nothing yet";

function describeWebView() {
  const ps = spawnSync(
    "powershell",
    ["-NoProfile", "-Command", "Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | Select-Object -First 3 | ForEach-Object { $_.CommandLine }"],
    { encoding: "utf8" },
  );
  return (ps.stdout ?? "").slice(0, 1500);
}

async function pageTarget() {
  for (let i = 0; i < 300; i++) {
    if (appExited) throw new Error("puddle-app exited before its window was up");
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      lastSeen = JSON.stringify(list.map((t) => ({ type: t.type, url: t.url })));
      const page = list.find((t) => t.type === "page" && /^http:\/\/127\.0\.0\.1:\d+\//.test(t.url));
      if (page) return page;
    } catch (err) {
      lastSeen = `fetch failed: ${err}`;
    }
    await sleep(400);
  }
  throw new Error(`no page on 127.0.0.1 showed up in WebView2's targets; last seen: ${lastSeen}\nwebview2 processes:\n${describeWebView()}`);
}

function connect(url) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    let next = 1;
    const pending = new Map();
    const listeners = new Map();
    ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      const listener = typeof m.method === "string" && listeners.has(m.method) ? listeners.get(m.method) : undefined;
      if (typeof listener === "function") listener(m.params);
      const p = pending.get(m.id);
      if (p) {
        pending.delete(m.id);
        m.error ? p.reject(new Error(JSON.stringify(m.error))) : p.resolve(m.result);
      }
    };
    ws.onerror = () => reject(new Error("DevTools websocket failed"));
    const send = (method, params = {}) => {
      const id = next++;
      const done = new Promise((res, rej) => pending.set(id, { resolve: res, reject: rej }));
      ws.send(JSON.stringify({ id, method, params }));
      return done;
    };
    ws.onopen = () =>
      resolve({
        evaluate: async (expression) => {
          const id = next++;
          const done = new Promise((res, rej) => pending.set(id, { resolve: res, reject: rej }));
          ws.send(JSON.stringify({ id, method: "Runtime.evaluate", params: { expression, returnByValue: true, awaitPromise: true } }));
          const r = await done;
          if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
          return r.result.value;
        },
        send,
        on: (method, listener) => listeners.set(method, listener),
        // Runs a function declared in this file inside the page, its arguments passed as values (never spliced into code).
        call: async (fn, ...args) => {
          const id = next++;
          const global = await send("Runtime.evaluate", { expression: "globalThis" });
          const done = new Promise((res, rej) => pending.set(id, { resolve: res, reject: rej }));
          ws.send(JSON.stringify({ id, method: "Runtime.callFunctionOn", params: { objectId: global.result.objectId, functionDeclaration: fn.toString(), arguments: args.map((value) => ({ value })), returnByValue: true, awaitPromise: true } }));
          const r = await done;
          if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
          return r.result.value;
        },
        close: () => ws.close(),
      });
  });
}

// The main window leaves drags to the page (Tauri's drop handler off): on Windows the handler swallows the page's own HTML5
// drag and drop, so the Identities reorder did nothing. A drag between two rows is driven the way WebView2 gets one from a
// user (a mouse press and moves with the drag intercepted, then the drag events on the target), and the new order is read from
// the API. A file dropped outside a drop zone must leave the page where it is and say where files go.
async function checkMainWindowDragAndDrop() {
  const api = (method, path, body) =>
    page.call(
      async (m, p, b) => {
        const r = await fetch(p, { method: m, headers: { Authorization: "Bearer " + window.__PUDDLE__.token, "Content-Type": "application/json" }, body: b });
        return { status: r.status, body: await r.json() };
      },
      method,
      path,
      body === undefined ? undefined : JSON.stringify(body),
    );
  const order = async () => (await api("GET", "/api/identities")).body.identities.map((i) => i.label);
  for (const label of ["Drag A", "Drag B"]) {
    const made = await api("POST", "/api/identities", { label, author: { name: label, email: "drag@example.com" }, credentials: [] });
    check(`the API takes the identity ${label}`, made.status === 200 || made.status === 201, JSON.stringify(made));
  }
  const before = await order();
  await page.call(() => location.assign("/identities"));
  let rows = 0;
  for (let i = 0; i < 100 && rows < 2; i++) {
    await sleep(300);
    rows = await page.call(() => document.querySelectorAll("tr[data-identity-id]").length).catch(() => 0);
  }
  const centre = (label) =>
    page.call((l) => {
      const row = [...document.querySelectorAll("tr[data-identity-id]")].find((r) => r.querySelector("th a")?.textContent.trim() === l);
      const b = row.querySelector("th").getBoundingClientRect();
      return { x: Math.round(b.left + 20), y: Math.round(b.top + b.height / 2) };
    }, label);
  const from = await centre("Drag A");
  const to = await centre("Drag B");
  let intercepted;
  page.on("Input.dragIntercepted", (p) => (intercepted = p.data));
  await page.send("Input.setInterceptDrags", { enabled: true });
  const mouse = (type, x, y, buttons) => page.send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons, clickCount: 1 });
  await mouse("mouseMoved", from.x, from.y, 0);
  await mouse("mousePressed", from.x, from.y, 1);
  for (let i = 1; i <= 8; i++) await mouse("mouseMoved", from.x + i, from.y + i, 1);
  for (let i = 0; i < 50 && !intercepted; i++) await sleep(100);
  check("pressing and moving on an identity row starts a drag in the window", !!intercepted, JSON.stringify(intercepted));
  if (intercepted) {
    for (const type of ["dragEnter", "dragOver", "drop"]) {
      await page.send("Input.dispatchDragEvent", { type, x: to.x, y: to.y, data: intercepted });
    }
  }
  await page.send("Input.setInterceptDrags", { enabled: false });
  await mouse("mouseReleased", to.x, to.y, 0);
  const expected = [...before.slice(0, -2), "Drag B", "Drag A"];
  let after = before;
  for (let i = 0; i < 50 && JSON.stringify(after) !== JSON.stringify(expected); i++) {
    await sleep(200);
    after = await order();
  }
  check("dragging one identity onto another reorders them, read back from the API", JSON.stringify(after) === JSON.stringify(expected), `${JSON.stringify(before)} -> ${JSON.stringify(after)}`);

  const dir = mkdtempSync(join(tmpdir(), "puddle-drop-"));
  const file = join(dir, "dropped.txt");
  writeFileSync(file, "dropped\n");
  const href = await page.call(() => location.href);
  for (const type of ["dragEnter", "dragOver", "drop"]) {
    await page.send("Input.dispatchDragEvent", { type, x: 300, y: 300, data: { items: [], files: [file], dragOperationsMask: 1 } });
  }
  let notice = "";
  for (let i = 0; i < 50 && !notice; i++) {
    notice = await page.call(() => document.querySelector('[data-testid="file-drop-notice"]')?.textContent.replace(/\s+/g, " ").trim() ?? "");
    if (!notice) await sleep(100);
  }
  const hrefAfter = await page.call(() => location.href);
  rmSync(dir, { recursive: true, force: true });
  check("a file dropped outside a drop zone leaves the page where it is", hrefAfter === href, `${href} -> ${hrefAfter}`);
  check(
    "a file dropped outside a drop zone says where files go",
    notice === "Puddle does not take dropped files here. Drop them in the editor's explorer, or use Paste on the workspace page. Dismiss",
    notice,
  );
}

let page;
try {
  const target = await pageTarget();
  page = await connect(target.webSocketDebuggerUrl);
  const run = (body) => page.evaluate(`(async () => { ${body} })()`);

  // A fresh install opens the first-run flow, which has the whole window (no sidebar). Go through it
  // the way a user does: press "Skip setup".
  let welcome;
  for (let i = 0; i < 100; i++) {
    welcome = await run(`return { origin: location.origin, path: location.pathname, title: document.title,
      heading: document.querySelector('h1')?.textContent ?? "",
      skip: [...document.querySelectorAll('button')].some((b) => b.textContent.trim() === "Skip setup"),
      links: document.querySelectorAll('nav[aria-label="Main"] a').length };`).catch(() => undefined);
    if (welcome?.skip) break;
    await sleep(400);
  }
  check(
    "a fresh install opens the first-run welcome screen, without the sidebar",
    welcome?.path === "/welcome" && welcome.title === "Welcome - Puddle" && welcome.heading === "Welcome to Puddle" && welcome.skip && welcome.links === 0,
    JSON.stringify(welcome),
  );
  // The app's own window runs only Puddle's bundle, so it keeps the prototype frozen against pollution.
  check("the app window's Object.prototype is frozen", await run(`return Object.isFrozen(Object.prototype);`) === true);
  await run(`[...document.querySelectorAll('button')].find((b) => b.textContent.trim() === "Skip setup")?.click(); return true;`);
  // Skipping asks first: the confirmation's own Skip setup button ends the setup.
  for (let i = 0; i < 75; i++) {
    const confirmed = await run(`const b = [...document.querySelectorAll('[role="alertdialog"] button')].find((b) => b.textContent.trim() === "Skip setup"); b?.click(); return !!b;`).catch(() => false);
    if (confirmed) break;
    await sleep(400);
  }

  // The sections the sidebar has today (ui/src/lib/nav.ts). A new section must not turn this test
  // red; losing one must. The Playwright shell tests count the sections, on the same engine.
  const KNOWN_SECTIONS = ["/workspaces", "/inbox", "/rules", "/activity", "/identities", "/settings"];
  const hasKnownSections = (hrefs) => KNOWN_SECTIONS.every((href) => hrefs?.includes(href));
  let shell;
  for (let i = 0; i < 100; i++) {
    shell = await run(`return { origin: location.origin, title: document.title,
      hrefs: [...document.querySelectorAll('nav[aria-label="Main"] a')].map((a) => a.getAttribute("href")) };`).catch(() => undefined);
    if (hasKnownSections(shell?.hrefs)) break;
    await sleep(400);
  }
  check("skipping the setup shows the app from the in-process API, with its sections", hasKnownSections(shell?.hrefs), JSON.stringify(shell));
  const recorded = await run(`const r = await fetch("/api/first-run", { headers: { Authorization: "Bearer " + window.__PUDDLE__.token } });
    return { status: r.status, body: await r.json() };`).catch((err) => ({ error: String(err) }));
  check("the API records that the setup is done", recorded?.status === 200 && recorded.body?.completed === true, JSON.stringify(recorded));
  check("served from 127.0.0.1", /^http:\/\/127\.0\.0\.1:\d+$/.test(shell?.origin ?? ""), shell?.origin);
  check("title carries the app name", /Puddle/.test(shell?.title ?? ""), shell?.title);

  const token = await run(`const t = window.__PUDDLE__ && window.__PUDDLE__.token;
    return { type: typeof t, length: t ? t.length : 0, frozen: Object.isFrozen(window.__PUDDLE__) };`);
  check("the page holds a 64-character token, frozen", token.type === "string" && token.length === 64 && token.frozen);

  if (backend === "fixture") {
    let badge = "";
    for (let i = 0; i < 100 && !badge.includes("1 pending"); i++) {
      badge = await run(`const b = document.querySelector('[data-testid="pending-badge"]'); return b ? b.textContent : "";`);
      if (!badge.includes("1 pending")) await sleep(300);
    }
    check("the fixture's pending request shows in the sidebar badge", badge.includes("1 pending"), badge.trim());
    await checkMainWindowDragAndDrop();
  } else {
    // The fixture answers 503 here: only the host runs the system check.
    const doctor = await run(`const r = await fetch("/api/doctor?boot=false", { headers: { Authorization: "Bearer " + window.__PUDDLE__.token } });
      const body = await r.json(); return { status: r.status, checks: (body.checks ?? []).map((c) => c.id + "=" + c.status) };`).catch((err) => ({ error: String(err) }));
    check("the host answers the system check", doctor?.status === 200 && doctor.checks.length > 0, JSON.stringify(doctor));
    const list = await run(`const r = await fetch("/api/workspaces", { headers: { Authorization: "Bearer " + window.__PUDDLE__.token } });
      return { status: r.status, body: await r.json() };`).catch((err) => ({ error: String(err) }));
    check("the host's workspace list is empty on a fresh data folder", list?.status === 200 && list.body?.workspaces?.length === 0, JSON.stringify(list));
  }
  // The window runs on an environment Puddle built, with custom crash reporting on (no crash dump
  // goes to Microsoft); a failure to build one is logged and falls back to the library's.
  check(
    "the window runs on Puddle's own WebView2 environment, crash-report upload off",
    appLog.includes("WebView2 environment with custom crash reporting created") && !appLog.includes("no WebView2 environment of our own"),
  );
  const banner = await run(`const s = document.querySelector('[role="status"]'); return s ? s.textContent : "";`);
  check("no 'can't sign in' banner", !banner.includes("can't sign in"), banner.trim());

  // The main window has no Tauri permissions: every command is refused (or there is no bridge).
  const refused = await run(`
    const internals = window.__TAURI_INTERNALS__;
    if (!internals || typeof internals.invoke !== "function") return { bridge: false, results: [] };
    const commands = ["ping", "plugin:app|version", "plugin:notification|notify", "plugin:opener|open_url", "plugin:path|resolve_directory", "plugin:event|listen"];
    const results = await Promise.all(commands.map((cmd) =>
      internals.invoke(cmd, cmd === "plugin:opener|open_url" ? { url: "https://example.org/" } : {})
        .then(() => ({ cmd, refused: false, message: "succeeded" }),
              (e) => ({ cmd, refused: true, message: String(e) }))));
    return { bridge: true, results };`);
  console.log(`     IPC bridge present: ${refused.bridge}`);
  for (const r of refused.results) {
    check(`invoke ${r.cmd} is refused`, r.refused && /not allowed/i.test(r.message), r.message.split("\n")[0]);
  }
  if (backend === "host") {
    const closeMainWindow = () =>
      spawnSync("powershell", ["-NoProfile", "-Command", `(Get-Process -Id ${app.pid}).CloseMainWindow() | Out-Null`], { stdio: "inherit" });
    // By default the close button hides the window in the tray and Puddle keeps running.
    closeMainWindow();
    await Promise.race([exited, sleep(8_000)]);
    check(
      "closing the window with the default setting keeps Puddle running in the tray",
      !appExited && /hid the window in the tray/.test(appLog),
      `exited: ${appExited}, log: ${appLog.split("\n").filter((l) => l.includes("tray")).join(" | ")}`,
    );
    // A second launch brings the hidden window back (the tray's Open does the same).
    spawnSync(exe, [], { env, stdio: "ignore", timeout: 60_000 });
    const back = await run(`return { origin: location.origin, token: typeof window.__PUDDLE__?.token };`).catch((err) => ({ error: String(err) }));
    check("the window comes back with its page and token", back?.token === "string", JSON.stringify(back));
    // With "quit" chosen in Settings, the close button closes the window, the app quits and runs the quit sequence.
    const chosen = await run(`const headers = { Authorization: "Bearer " + window.__PUDDLE__.token, "Content-Type": "application/json" };
      const view = await (await fetch("/api/settings", { headers })).json();
      const { workspace_defaults, vscode_server, tools, limits, revision } = view;
      const r = await fetch("/api/settings", { method: "PUT", headers,
      body: JSON.stringify({ workspace_defaults, vscode_server, tools, limits, revision, ui: { ...view.ui, close_behaviour: "quit" } }) });
      return { status: r.status, close: (await r.json()).ui?.close_behaviour };`).catch((err) => ({ error: String(err) }));
    check("the close choice is saved through the API", chosen?.status === 200 && chosen.close === "quit", JSON.stringify(chosen));
    page.close();
    page = undefined;
    closeMainWindow();
    await Promise.race([exited, sleep(90_000)]);
    check("closing the window ends the program by itself", appExited && appExitCode === 0, `exited: ${appExited}, code: ${appExitCode}`);
    check(
      "the quit stopped the workspaces before the API",
      /stopped.*WorkspacesStopped.*ApiStopped/.test(appLog),
      appLog.split("\n").filter((l) => l.includes("stopped")).join(" | "),
    );
  }
} catch (err) {
  check("the smoke test ran to the end", false, String(err?.stack ?? err));
} finally {
  page?.close();
  if (!appExited) {
    // The whole tree: WebView2's processes are children of the app.
    spawnSync("taskkill", ["/PID", String(app.pid), "/T", "/F"], { stdio: "ignore" });
  }
  if (scratch) rmSync(scratch, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 });
}

if (failures.length > 0) {
  console.error(`\n${failures.length} check(s) failed: ${failures.join("; ")}`);
  process.exit(1);
}
console.log("\nsmoke test passed");
process.exit(0);
