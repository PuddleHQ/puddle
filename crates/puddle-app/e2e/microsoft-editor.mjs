// SPDX-License-Identifier: AGPL-3.0-or-later
// Microsoft's real VS Code server in the app's real WebView2 window, with no person (Windows only): the
// debug app runs the Puddle host on real microVMs, the server is Microsoft's pinned build (ci/vscode-server.sha256)
// chosen after the consent setting, and the editor window is opened from the Connect step and read over WebView2's
// DevTools Protocol (the debug app opens the main window's port, the editor window's is the next one).
//
//   1. a two-checkout workspace opens in the window on the volume root (`?folder=/workspace`) with both checkouts at the top;
//   2. a test extension (fixtures/canary-secret) keeps a made-up session in the editor's secret storage;
//   3. the window is closed the way the close button does it and opened again from the Connect step: the extension
//      finds the same session in secret storage (still signed in), on a new extension host.
//   4. two more workspaces, so three editor windows are open at once: each shows its own roots, and a command typed in its
//      terminal runs in its own guest (`hostname`, and the workspace's name); closing all three leaves no editor WebView2 process
//      of those workspaces and no extension host in any guest.
//
//      The editor window's own file transfer, one result line each (`TRANSFER <probe>: works|does not|not run: <why>`, none of them
//      fails the run, they are measurements): a file, a folder and a 500 MiB file dropped on the explorer (CDP Input.dispatchDragEvent,
//      sha256 compared in the guest), Ctrl+V of a host file in the explorer (a DevTools key event, then real SendInput keys), text copied in the editor and in the terminal read back
//      from the host clipboard, and a drag-out attempt (the payload the page offers when a drag starts on a file row).
//
//      A file of the guest is downloaded from the reopened window: it lands in the Downloads folder with the guest's bytes, and a second
//      download of the same name is saved as `name (1).ext` beside it (the first file is not replaced).
//
//   5. the editor update against Microsoft's real server: a workspace starts on the pinned build with automatic updates
//      on, the agent stages Microsoft's newest build beside it, and with a window open the staged build is not switched to; once
//      the window is closed the host's ask switches, the pinned build is deleted after the new one accepted a connection, and
//      the window opened again runs the new build and finds the same session in secret storage.
//
// Puddle allows none of Microsoft's hosts by itself (rules spec R-41): the first download waits in the Inbox. The run approves
// each of Microsoft's two download hosts once, for every workspace, the way the Inbox's Allow does (`POST /api/pending/{id}/approve`),
// and checks that the Inbox named what each was for; nothing else is approved, and no rule is made any other way.
//
// Why the pinned build is put on the volume by this script: the product installs the newest build by itself, and
// this run must not change when Microsoft ships; the script waits for that install, then replaces the build the
// editor starts with the pinned one and restarts the workspace. Automatic updates are switched off for the run, except in step 5.
//
// Environment: PUDDLE_APP_EXE (a debug build without the `fixture` feature, with `runtime/` beside it),
// PUDDLE_AGENT_BIN (the guest agent), MS_EDITOR_PIN (ci/vscode-server.sha256), MS_EDITOR_OUT (a folder for pictures and
// logs), CDP_PORT (default 9340; the editor windows take every second port after it, one per workspace). Plain Node 24, no packages.
import { spawn, spawnSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { closeSync, createReadStream, existsSync, readdirSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync, writeSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { connect } from "./cdp.mjs";
import { onChildEnd } from "./child-end.mjs";
import { GiveUp, until } from "./poll.mjs";
import { Uia } from "./uia.mjs";
import { apiCall } from "./api-call.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const exe = process.env.PUDDLE_APP_EXE;
if (!exe) throw new Error("set PUDDLE_APP_EXE to the built puddle-app");
if (!process.env.PUDDLE_AGENT_BIN) throw new Error("set PUDDLE_AGENT_BIN to the guest agent");
if (!process.env.MS_EDITOR_PIN) throw new Error("set MS_EDITOR_PIN to ci/vscode-server.sha256");
const out = process.env.MS_EDITOR_OUT ?? join(tmpdir(), "puddle-ms-editor");
mkdirSync(out, { recursive: true });
const mainPort = Number(process.env.CDP_PORT ?? 9340);
const editorPort = mainPort + 1;
const NAME = "msedit";
const MICROSOFT_TERMS = "https://code.visualstudio.com/license/server";

// The pin: `<release> <commit> <sha256>`.
const [release, commit, sha256] = readFileSync(process.env.MS_EDITOR_PIN, "utf8")
  .split("\n")
  .find((line) => line.trim() && !line.startsWith("#"))
  .trim()
  .split(/\s+/);

const failures = [];
function check(name, ok, detail = "") {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(name);
}
const note = (text) => console.log(`     ${text}`);

// ---- the app ----------------------------------------------------------------------------------------

const dataDir = mkdtempSync(join(tmpdir(), "puddle-ms-data-"));
const connectionFile = join(dataDir, "api.json");
const app = spawn(exe, [], {
  stdio: ["ignore", "inherit", "pipe"],
  env: {
    ...process.env,
    PUDDLE_APP_DATA_DIR: dataDir,
    PUDDLE_CONNECTION_FILE: connectionFile,
    PUDDLE_APP_DEBUG_PORT: String(mainPort),
    PUDDLE_LOG: "puddle_app=debug,puddle_host=debug,info",
  },
});
let appLog = "";
app.stderr.on("data", (chunk) => {
  appLog += chunk;
  process.stderr.write(chunk);
});
let appExited = false;
onChildEnd(app, (code) => {
  appExited = true;
  console.log(`puddle-app exited (${code})`);
});

let conn;
function api(method, path, body) {
  return apiCall(conn.url, conn.token, method, path, body);
}

// Saves global settings as a client does: the current ones with `patch` (one section each) laid over them and the revision they were read at.
async function saveGlobalSettings(patch) {
  const view = (await api("GET", "/api/settings")).json;
  // One level deeper than a section: `local_toggles` must go back with all its keys, not just the one changed.
  const merge = (base, over) =>
    Object.fromEntries(Object.entries({ ...base, ...over }).map(([k, v]) => [k, v && typeof v === "object" && !Array.isArray(v) && base?.[k] && over?.[k] ? merge(base[k], over[k]) : v]));
  const section = (key) => merge(view[key], patch[key]);
  return api("PUT", "/api/settings", {
    workspace_defaults: section("workspace_defaults"),
    vscode_server: section("vscode_server"),
    ui: section("ui"),
    tools: section("tools"),
    limits: section("limits"),
    revision: view.revision,
  });
}

// ---- the guest, through the runtime's own msb -----------------------------------------------------

const runtimeDir = join(dirname(exe), "runtime");
const msbEnv = {
  ...process.env,
  MSB_PATH: join(runtimeDir, "msb.exe"),
  MSB_HOME: join(dataDir, "msb"),
  MSB_CONFIG_PATH: join(dataDir, "msb", "config.json"),
};

/** A script in the guest as root; the script text is one argument, so nothing of it runs on this machine. */
function guest(id, script, within = 600_000) {
  const child = spawn(msbEnv.MSB_PATH, ["exec", id, "--", "sh", "-c", 'exec sh -c "$1"', "_", script], { env: msbEnv, stdio: ["ignore", "pipe", "pipe"] });
  let text = "";
  child.stdout.on("data", (c) => (text += c));
  child.stderr.on("data", (c) => (text += c));
  const timer = setTimeout(() => child.kill(), within);
  return new Promise((resolve) =>
    child.on("close", (code) => {
      clearTimeout(timer);
      resolve({ code, text });
    }),
  );
}

// ---- windows over the DevTools Protocol ---------------------------------------------------------

/** The first page target of the WebView2 on `port` whose url matches `pattern`. */
async function pageTarget(port, pattern) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(5000) })).json(); // fetch-ok: the editor window's debug port, not the app's API
  return list.find((t) => t.type === "page" && pattern.test(t.url));
}
async function page(port, pattern, within = 120_000) {
  const target = await until(`a page matching ${pattern} on DevTools port ${port}`, () => pageTarget(port, pattern), within, 500);
  return connect(target.webSocketDebuggerUrl);
}
let shots = 0;
async function picture(handle, name) {
  try {
    const shot = await handle.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(out, `${String(++shots).padStart(2, "0")}-${name}.png`), Buffer.from(shot.data, "base64"));
  } catch (err) {
    note(`no picture of ${name}: ${err.message}`);
  }
}

const EXPLORER_READY = "document.querySelectorAll('.explorer-folders-view .monaco-list-row .label-name').length >= 2";
const EXPLORER_ROWS = `[...document.querySelectorAll('.explorer-folders-view .monaco-list-row')].map(r => ({ name: r.querySelector('.label-name')?.textContent, level: r.getAttribute('aria-level') }))`;
const WINDOW_STATE = `(() => {
  const text = (e, n) => (e?.textContent || '').replace(/\\s+/g, ' ').slice(0, n);
  const all = (selector, n) => [...document.querySelectorAll(selector)].map(e => text(e, n));
  return { href: location.href, rows: all('.explorer-folders-view .monaco-list-row', 80), sidebar: text(document.querySelector('.part.sidebar .title-label'), 80),
    dialogs: all('.monaco-dialog-box', 400), notifications: all('.notifications-toasts .notification-list-item', 300), status: text(document.querySelector('.part.statusbar'), 400),
    body: text(document.body, 300) };
})()`;

/** Waits for the editor window's explorer and returns where the window is and its rows; a failure says what it shows. */
async function explorerOf(handle, what) {
  const deadline = Date.now() + 300_000;
  for (;;) {
    const ready = await handle.evaluate(EXPLORER_READY).catch(() => false);
    if (ready) break;
    if (Date.now() > deadline) {
      const state = await handle.evaluate(WINDOW_STATE).catch((e) => `(not read: ${e.message})`);
      await picture(handle, `${what}-no-explorer`);
      throw new Error(`${what}: the explorer did not get ready; the window shows ${JSON.stringify(state)}`);
    }
    await sleep(1000);
  }
  return {
    rows: await handle.evaluate(EXPLORER_ROWS),
    where: await handle.evaluate("({ href: location.href, search: decodeURIComponent(location.search), path: location.pathname })"),
  };
}

// ---- the run ---------------------------------------------------------------------------------------

let uia;
let id;

/** Presses Connect, then "Open isolated VS Code", in the main window as a person does. */
async function connectFromTheMainWindow(name = NAME) {
  const main = await page(mainPort, /^http:\/\/127\.0\.0\.1:\d+\//);
  try {
    const clicked = (script) => main.evaluate(`(() => { ${script} })()`, true);
    await clicked(`document.querySelector('nav[aria-label="Main"] a[href="/workspaces"]')?.click(); return true;`);
    // A status change empties the row's actions until the list is read again, so Connect can be
    // disabled for a moment after a start, and a click on a disabled button does nothing: press it
    // once it is enabled, as a person would, and say whether it was ever seen disabled.
    let disabledSeen = 0;
    const t0 = Date.now();
    await until(
      "the Connect button of the workspace to be enabled, and pressed",
      async () => {
        const seen = await clicked(`const b = [...document.querySelectorAll('button')].find((b) => b.textContent.replace(/\\s+/g, ' ').trim() === 'Connect to ${name}'); if (!b) return 'absent'; if (b.disabled) return 'disabled'; b.click(); return 'pressed';`);
        if (seen === "disabled") disabledSeen += 1;
        return seen === "pressed";
      },
      60_000,
      500,
    );
    note(`${name}: Connect pressed after ${Date.now() - t0} ms; seen disabled first ${disabledSeen} time(s)`);
    await until(
      "the Connect step's browser button",
      () => main.evaluate(`[...document.querySelectorAll('button')].some((b) => b.textContent.trim() === 'Open isolated VS Code')`),
      30_000,
      300,
    ).catch(async (err) => {
      const shows = await main
        .evaluate(`[...document.querySelectorAll('button, [role=dialog], [role=status]')].map((e) => e.tagName + (e.disabled ? '(disabled)' : '') + ': ' + e.textContent.replace(/\\s+/g, ' ').trim().slice(0, 80))`)
        .catch((e) => `(not read: ${e.message})`);
      await picture(main, `connect-${name}-no-step`);
      throw new Error(`${err.message}; the main window shows ${JSON.stringify(shows)}`);
    });
    await clicked(`[...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Open isolated VS Code').click(); return true;`);
  } finally {
    main.close();
  }
}

const canaryLogOf = async (wsId) => (await guest(wsId, "cat /tmp/canary-secret.log 2>/dev/null; true", 60_000)).text;
const canaryLog = () => canaryLogOf(id);
const serverNow = () => guest(id, "curl -s --max-time 3 http://127.0.0.1:41337/version", 60_000).then((r) => r.text.trim());


/** The workspace `name` made with no repository, run once and not busy; returns its id. */
async function createRunning(name, memory = 1536) {
  const made = await api("POST", "/api/workspaces", { name, repositories: [], memory_mib: memory });
  check(`the workspace ${name} is accepted`, made.status === 202, `${made.status} ${made.body.slice(0, 200)}`);
  let kicked = false;
  const w = await until(
    `the workspace ${name} to run`,
    async () => {
      const found = (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.name === name);
      if (!found) return false;
      if (["crashed", "volume_missing"].includes(found.status)) throw new GiveUp(`${name} is ${found.status}`);
      if (found.status === "running" && !found.busy) return found;
      if (!kicked && !found.busy && ["created", "stopped"].includes(found.status)) {
        kicked = true;
        await api("POST", `/api/workspaces/${found.id}/start`);
      }
      return false;
    },
    900_000,
    2000,
  );
  return w.id;
}

/** Microsoft's server download: the update service, and the host its downloads redirect to. */
const MICROSOFT_DOWNLOAD_HOSTS = ["update.code.visualstudio.com", "vscode.download.prss.microsoft.com"];
/** What the Inbox says each one is for. */
const DOWNLOAD_PURPOSE = "VS Code server download";
/** Each approval made: `host (purpose)`. */
const approvals = [];
let approver;

/**
 * Approves each of Microsoft's download hosts once, for every workspace, as soon as a request for it waits in the Inbox: the
 * user's one approval per host. Runs until `stop()`; every other waiting request stays for nobody.
 */
function approveMicrosoftDownloads() {
  let stopped = false;
  const done = (async () => {
    while (!stopped) {
      const waiting = (await api("GET", "/api/pending").catch(() => undefined))?.json?.requests ?? [];
      for (const row of waiting) {
        if (row.state !== "requested" || !MICROSOFT_DOWNLOAD_HOSTS.includes(row.host)) continue;
        const reply = await api("POST", `/api/pending/${row.id}/approve`, { scope: "global" });
        approvals.push(`${row.host} (${row.purpose})`);
        note(`approved in the inbox for every workspace: ${row.host}, "${row.purpose}" -> ${reply.status}`);
      }
      await sleep(1000);
    }
  })();
  return {
    async stop() {
      stopped = true;
      await done;
    },
  };
}

/** Waits until the editor's own install of the newest build is confirmed in `wsId`'s guest (as for the first workspace). */
async function waitOwnInstall(wsId) {
  const dir = `/workspace/.puddle/vscode-server/servers`;
  await until(
    `the editor of ${wsId} to install its own build`,
    async () => {
      const named = (await guest(wsId, `cat ${dir}/current 2>/dev/null`, 60_000)).text.trim();
      if (!/^[0-9a-f]{40}$/.test(named)) return false;
      const confirmed = (await guest(wsId, `cat ${dir}/confirmed 2>/dev/null`, 60_000)).text.trim();
      return confirmed === named;
    },
    600_000,
    5000,
  ).catch(async (err) => {
    // As for the first workspace: a timeout alone says nothing about whether the download, the unpack or the start stalled.
    const seen = await guest(wsId, `ls -la ${dir}; for f in current confirmed previous; do echo "== $f"; cat ${dir}/$f 2>&1; done; ps -eo pid,etime,args | grep -E 'curl|wget|code-server' | grep -v grep; tail -n 60 /run/puddle/agent.log`, 60_000);
    throw new Error(`${err.message}; the guest shows:\n${seen.text}`);
  });
  return dir;
}

/**
 * Guest shell lines that download the pinned build to `$tmp` and verify it against the pin's sha256. A transient network
 * failure (a reset, a timeout, a truncated file) is retried up to 5 times, 5 s apart, and is not a test failure; if every
 * attempt fails the script exits 1 with the last curl error, its exit code and the expected and actual hash.
 * (Observed: `curl: (56) Connection reset by peer` in one of six dispatches.) `--retry-all-errors` needs curl 7.71,
 * so the outer retry is a shell loop around curl's own `--retry`.
 */
function fetchPinned() {
  return [
    `url="https://update.code.visualstudio.com/commit:$commit/server-linux-x64-web/stable"; want=${sha256}; ok=0; n=0; got=none; rc=0`,
    `while [ $n -lt 5 ]; do n=$((n+1)); rc=0; : > "$tmp"`,
    `  curl -fsSL --connect-timeout 20 --max-time 600 --retry 3 --retry-delay 5 -o "$tmp" "$url" 2>/tmp/pin-curl.err || rc=$?`,
    `  if [ $rc -eq 0 ]; then got=$(sha256sum "$tmp" | cut -d' ' -f1); if [ "$got" = "$want" ]; then ok=1; break; fi; echo "pinned build download attempt $n: sha256 mismatch: expected $want actual $got" >&2; else echo "pinned build download attempt $n: curl exit $rc: $(cat /tmp/pin-curl.err)" >&2; fi`,
    `  sleep 5; done`,
    `if [ $ok -ne 1 ]; then echo "PINNED BUILD DOWNLOAD FAILED after $n attempts: $url; last curl exit $rc: $(cat /tmp/pin-curl.err); expected sha256 $want, actual $got" >&2; exit 1; fi`,
    `[ $n -eq 1 ] || echo "pinned build download succeeded on attempt $n"`,
  ];
}

/** The pinned build and the checkouts `checkouts`, put on the volume of `wsId` as root. */
async function putPinned(wsId, dir, checkouts, withCanary = false) {
  const data = `/workspace/.puddle/vscode-server`;
  const extension = `${data}/extensions/puddle-test.canary-secret-0.0.1`;
  const files = ["package.json", "extension.js"].map((name) => [name, readFileSync(join(here, "fixtures", "canary-secret", name)).toString("base64")]);
  const registry = JSON.stringify([
    { identifier: { id: "puddle-test.canary-secret" }, version: "0.0.1", location: { $mid: 1, path: extension, scheme: "file" }, relativeLocation: "puddle-test.canary-secret-0.0.1", metadata: {} },
  ]);
  const canary = withCanary
    ? [
        `mkdir -p ${extension}`,
        ...files.map(([name, b64]) => `printf '%s' '${b64}' | base64 -d > ${extension}/${name}`),
        `printf '%s' '${registry}' > ${data}/extensions/extensions.json`,
        `if id agent >/dev/null 2>&1; then chown -R agent:agent ${data}/extensions; fi`,
        "rm -f /tmp/canary-secret.log",
      ]
    : [];
  const script = [
    "set -eu",
    `builds=${dir}; commit=${commit}; tmp=$builds/$commit.tar.gz.partial`,
    ...fetchPinned(),
    `rm -rf "$builds/$commit.partial" "$builds/$commit"`,
    `mkdir "$builds/$commit.partial"`,
    `tar -xzf "$tmp" -C "$builds/$commit.partial" --strip-components=1`,
    `rm -f "$tmp"`,
    `[ -f "$builds/$commit.partial/bin/code-server" ]`,
    `mv "$builds/$commit.partial" "$builds/$commit"`,
    `: > "$builds/$commit/.puddle-installed"`,
    `printf '%s' "$commit" > "$builds/current"`,
    ...canary,
    `cd /workspace`,
    ...checkouts.map((c) => `[ -d ${c}/.git ] || git init -q ${c}`),
    `if id agent >/dev/null 2>&1; then chown -R agent:agent ${checkouts.join(" ")}; fi`,
    "echo pinned-installed",
  ].join("\n");
  return guest(wsId, script, 900_000);
}

/** Stops and starts the workspace, waiting for each end. */
async function restart(wsId) {
  for (const step of ["stop", "start"]) {
    await api("POST", `/api/workspaces/${wsId}/${step}`);
    await until(
      `${wsId} to finish ${step}`,
      async () => {
        const w = (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.id === wsId);
        return w && !w.busy && w.status === (step === "stop" ? "stopped" : "running") ? w : false;
      },
      300_000,
      2000,
    );
  }
}

/** The editor window of workspace `wsId`: its own WebView2 process has its own DevTools port (every second port after the first window's). */
async function editorOf(wsId, slot) {
  return page(editorPort + 2 * slot, new RegExp(`^https?://${wsId}\\.localhost:\\d+/`), 240_000);
}

/**
 * Downloads a file of the guest from the editor window twice, the way the editor's Download does (an anchor with a `download` name
 * on the bytes the page read from the server), and compares what the Downloads folder holds with the guest's own checksum.
 */
async function downloadFromTheWindow(handle) {
  const name = "puddle-download-probe.bin";
  const downloads = join(process.env.USERPROFILE ?? homedir(), "Downloads");
  const files = [join(downloads, name), join(downloads, "puddle-download-probe (1).bin")];
  for (const f of files) rmSync(f, { force: true });
  const made = await guest(id, `head -c 300000 /dev/urandom > /workspace/${name} && sha256sum /workspace/${name}`);
  const want = made.text.trim().split(/\s+/)[0];
  const fetched = await handle.evaluate(
    `(async () => {
      const r = await fetch('/vscode-remote-resource?path=' + encodeURIComponent('/workspace/${name}') + location.search.replace(/^\\?/, '&'));
      if (!r.ok) return 'status ' + r.status;
      window.__probe = URL.createObjectURL(await r.blob());
      return 'ok';
    })()`,
    true,
  ).catch((e) => `(not read: ${e.message})`);
  check("the guest file was read by the editor page for the download", fetched === "ok", String(fetched));
  // A real mouse click on the anchor, as a person's click on Download: the webview limits a second automatic download without a fresh input event.
  const click = async () => {
    await handle.evaluate(`(() => { const a = document.createElement('a'); a.id = '__probe_link'; a.href = window.__probe; a.download = '${name}'; a.textContent = 'probe'; a.style.cssText = 'position:fixed;left:20px;top:20px;width:80px;height:30px;z-index:99999;background:#fff'; document.body.append(a); return true; })()`);
    for (const type of ["mousePressed", "mouseReleased"]) await handle.send("Input.dispatchMouseEvent", { type, x: 40, y: 35, button: "left", clickCount: 1 });
    await sleep(500);
    await handle.evaluate(`document.getElementById('__probe_link')?.remove(); true`);
  };
  await click();
  const first = await until("the first download in the Downloads folder", () => existsSync(files[0]) && readFileSync(files[0]).length === 300000, 60_000, 500).catch(() => false);
  check("the download is in the Downloads folder with the guest's bytes", first !== false && createHash("sha256").update(readFileSync(files[0])).digest("hex") === want, `${files[0]}, guest sha ${want}`);
  await click();
  const second = await until("the second download beside the first", () => existsSync(files[1]) && readFileSync(files[1]).length === 300000, 60_000, 500).catch(() => false);
  check("a second download of the same name is saved as name (1).ext and the first is kept", second !== false && createHash("sha256").update(readFileSync(files[0])).digest("hex") === want, `${files[1]}; the folder holds ${JSON.stringify(readdirSync(downloads).filter((n) => /puddle-download-probe/.test(n)))}`);
  for (const f of files) rmSync(f, { force: true });
}

// ---- the editor window's own file transfer (measurements, not gates) ----------------------------------

const transfer = [];
/** One result line per probe; `works` is true, false or null (not run). */
function record(probe, works, why) {
  const word = works === null ? "not run" : works ? "works" : "does not";
  transfer.push({ probe, result: word, why });
  console.log(`TRANSFER ${probe}: ${word}: ${why}`);
}
const sha256File = (path) =>
  new Promise((resolve, reject) => {
    const h = createHash("sha256");
    createReadStream(path).on("data", (c) => h.update(c)).on("error", reject).on("end", () => resolve(h.digest("hex")));
  });
/** One action of the SendInput helper (`click <x> <y>`, `keys ctrl+v`): real input, as a person's hands give it. */
const realInput = (action, ...args) => {
  const run = spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(here, "terminal-keys.ps1"), action, ...args], { encoding: "utf8", timeout: 60_000 });
  if (run.status !== 0) throw new Error(`input ${action} ${args.join(" ")} failed (${run.status}): ${run.stderr || run.error}`);
  return run.stdout.trim();
};
const clipboardPs = (script) => spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script], { encoding: "utf8" });
const dragEvent = (handle, type, x, y, files) => handle.send("Input.dispatchDragEvent", { type, x, y, data: { items: [], files, dragOperationsMask: 1 } });

/** The point on the explorer's empty area below its rows (a drop there lands on the opened folder, the volume root). */
async function explorerDropPoint(handle) {
  const r = await handle.evaluate(`(() => { const b = document.querySelector('.explorer-folders-view').getBoundingClientRect(); return { x: Math.round(b.left + b.width / 2), y: Math.round(b.bottom - 8) }; })()`);
  return r;
}

/** Drops host paths on the explorer as the browser sees a drop from the desktop. */
async function dropOnExplorer(handle, paths) {
  await handle.send("Page.bringToFront");
  const { x, y } = await explorerDropPoint(handle);
  for (const type of ["dragEnter", "dragOver", "drop"]) await dragEvent(handle, type, x, y, paths);
}

async function guestSha(path) {
  const r = await guest(id, `sha256sum ${path} 2>/dev/null`, 900_000);
  return r.text.trim().split(/\s+/)[0] || "";
}

async function dropProbe(handle, probe, paths, expect, within) {
  try {
    await dropOnExplorer(handle, paths);
    // `expect`: guest path -> host sha256; all must appear with equal hashes.
    let seen = {};
    const ok = await until(`${probe}: the dropped bytes in the guest`, async () => {
      for (const [gpath, want] of Object.entries(expect)) seen[gpath] = await guestSha(gpath);
      return Object.entries(expect).every(([g, w]) => seen[g] === w) || false;
    }, within, 5000).catch(() => false);
    if (ok) record(probe, true, `guest sha256 equal for ${Object.keys(expect).join(", ")}`);
    else {
      const state = await handle.evaluate(WINDOW_STATE).catch((e) => `(not read: ${e.message})`);
      await picture(handle, `${probe}-after-drop`);
      record(probe, false, `guest sha256 ${JSON.stringify(seen)} wanted ${JSON.stringify(expect)}; window shows ${JSON.stringify(state).slice(0, 600)}`);
    }
  } catch (e) {
    record(probe, false, `error: ${e.message.slice(0, 300)}`);
  }
}

async function transferProbes(handle) {
  const hostDir = mkdtempSync(join(tmpdir(), "puddle-drop-"));
  const small = join(hostDir, "drop-probe-file.txt");
  writeFileSync(small, `dropped ${Date.now()}\n`.repeat(50));
  const folder = join(hostDir, "drop-probe-dir");
  mkdirSync(join(folder, "sub"), { recursive: true });
  writeFileSync(join(folder, "a.txt"), "alpha\n".repeat(100));
  writeFileSync(join(folder, "sub", "b.txt"), "beta\n".repeat(100));
  const big = join(hostDir, "drop-probe-big.bin");
  const fd = openSync(big, "w");
  for (let i = 0; i < 500; i++) writeSync(fd, randomBytes(1024 * 1024));
  closeSync(fd);
  const paste = join(hostDir, "paste-probe-file.txt");
  writeFileSync(paste, "pasted from the host clipboard\n".repeat(20));
  try {
    await dropProbe(handle, "drop a file on the explorer", [small], { "/workspace/drop-probe-file.txt": await sha256File(small) }, 120_000);
    await dropProbe(handle, "drop a folder on the explorer", [folder], {
      "/workspace/drop-probe-dir/a.txt": await sha256File(join(folder, "a.txt")),
      "/workspace/drop-probe-dir/sub/b.txt": await sha256File(join(folder, "sub", "b.txt")),
    }, 180_000);
    await dropProbe(handle, "drop a 500 MiB file on the explorer", [big], { "/workspace/drop-probe-big.bin": await sha256File(big) }, 900_000);
  } catch (e) {
    record("drop on the explorer", false, `error: ${e.message.slice(0, 300)}`);
  }

  // Ctrl+V of a host file (a file list on the host clipboard) with the explorer focused.
  try {
    const set = clipboardPs(`Set-Clipboard -Path '${paste}'`);
    if (set.status !== 0) throw new Error(`host clipboard not set: ${set.stderr}`);
    await handle.send("Page.bringToFront");
    await handle.evaluate(`document.querySelector('.explorer-folders-view .monaco-list-row')?.click(); true`, true);
    for (const type of ["rawKeyDown", "keyUp"]) {
      await handle.send("Input.dispatchKeyEvent", { type, modifiers: 2, key: "v", code: "KeyV", windowsVirtualKeyCode: 86, commands: type === "rawKeyDown" ? ["paste"] : undefined });
    }
    const want = await sha256File(paste);
    const got = await until("the pasted host file in the guest", async () => (await guestSha("/workspace/paste-probe-file.txt")) === want || false, 30_000, 2000).catch(() => false);
    record("Ctrl+V of a host file in the explorer", Boolean(got), got ? "guest sha256 equal" : "no file appeared in the guest within 30 s");
  } catch (e) {
    record("Ctrl+V of a host file in the explorer", false, `error: ${e.message.slice(0, 300)}`);
  }

  // The same paste with real input: a real click on the explorer, then Ctrl+V through Win32 SendInput, so the keys take the path a
  // person's do (the window's accelerators and WebView2's own paste handling, which a DevTools key event skips).
  const realProbe = "Ctrl+V of a host file in the explorer (real keys)";
  try {
    const realPaste = join(hostDir, "paste-real-probe-file.txt");
    writeFileSync(realPaste, "pasted with real keys\n".repeat(20));
    const set = clipboardPs(`Set-Clipboard -Path '${realPaste}'`);
    if (set.status !== 0) throw new Error(`host clipboard not set: ${set.stderr}`);
    await handle.send("Page.bringToFront");
    // The window's own rectangle (from Win32) plus the row's place in the page: screenX is not trusted, it was not where the click went.
    const spot = await handle.evaluate(`(() => {
      const r = document.querySelector('.explorer-folders-view .monaco-list-row')?.getBoundingClientRect();
      if (!r) return null;
      return { x: r.left + r.width / 2, y: r.top + r.height / 2, dpr: window.devicePixelRatio, iw: window.innerWidth, ih: window.innerHeight, sx: window.screenX, sy: window.screenY };
    })()`);
    if (!spot) throw new Error("no explorer row to click");
    const listing = realInput("windows", String(app.pid));
    const win = listing.split("\n").map((l) => l.match(/^(\d+) "(msedit - [^"]*)" \[(-?\d+),(-?\d+) (\d+)x(\d+)\]/)).find(Boolean);
    if (!win) { record(realProbe, null, `not run: no msedit window in ${JSON.stringify(listing.slice(0, 400))}; page ${JSON.stringify(spot)}`); throw new GiveUp("no window"); }
    const fg = realInput("focus", win[1]);
    const [left, top, width, height] = win.slice(3).map(Number);
    const side = Math.max(0, (width - spot.iw * spot.dpr) / 2);
    const clientTop = top + height - spot.ih * spot.dpr - side;
    const px = Math.round(left + side + spot.x * spot.dpr);
    const py = Math.round(clientTop + spot.y * spot.dpr);
    await handle.evaluate(`window.__realClick = null; addEventListener('mousedown', (e) => { window.__realClick = { inExplorer: !!e.target.closest?.('.explorer-folders-view'), at: [e.clientX, e.clientY] }; }, { capture: true, once: true }); true`, true);
    realInput("click", String(px), String(py));
    await sleep(1000);
    const hit = await handle.evaluate("window.__realClick");
    const landed = Boolean(hit?.inExplorer);
    const tries = [{ fg, windows: listing.split("\n").map((l) => l.slice(0, 120)), window: win.slice(3).map(Number), page: spot, screen: [px, py], hit }];
    const focus = await handle.evaluate(`({ hasFocus: document.hasFocus(), active: document.activeElement?.className?.toString().slice(0, 80), clicks: ${JSON.stringify(tries)} })`);
    if (!landed) { record(realProbe, null, `not run: the real click never landed in the explorer ${JSON.stringify(focus)}`); throw new GiveUp("click missed"); }
    realInput("keys", "ctrl+v");
    const want = await sha256File(realPaste);
    const got = await until("the really pasted host file in the guest", async () => (await guestSha("/workspace/paste-real-probe-file.txt")) === want || false, 30_000, 2000).catch(() => false);
    record(realProbe, Boolean(got), got ? "guest sha256 equal" : `no file appeared in the guest within 30 s (page focus ${JSON.stringify(focus)})`);
    if (!got) await picture(handle, "paste-real-keys-after");
  } catch (e) {
    if (!(e instanceof GiveUp)) record(realProbe, false, `error: ${e.message.slice(0, 300)}`);
  }

  // Text copied in the editor and in the terminal, read back from the host clipboard.
  await copyProbes(handle);
  await dragOutProbe(handle);
  writeFileSync(join(out, "transfer-matrix.json"), JSON.stringify(transfer, null, 2));
  rmSync(hostDir, { recursive: true, force: true });
}

async function copyProbes(handle) {
  const key = async (spec) => {
    await handle.send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...spec });
    if (spec.text) await handle.send("Input.dispatchKeyEvent", { type: "char", ...spec });
    await handle.send("Input.dispatchKeyEvent", { type: "keyUp", ...spec });
  };
  const palette = async (command) => {
    await key({ key: "F1", code: "F1", windowsVirtualKeyCode: 112 });
    await sleep(1500);
    await handle.send("Input.insertText", { text: command });
    await sleep(1500);
    await key({ key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
    await sleep(1500);
  };
  const hostClipboard = () => (clipboardPs("Get-Clipboard -Raw").stdout ?? "").trim();
  const reset = () => clipboardPs("Set-Clipboard -Value 'puddle-clipboard-sentinel'");
  try {
    await guest(id, "printf 'EDITOR-COPY-MARKER\\n' > /workspace/copy-probe.txt", 60_000);
    reset();
    await handle.send("Page.bringToFront");
    await key({ key: "p", code: "KeyP", windowsVirtualKeyCode: 80, modifiers: 2 });
    await sleep(1500);
    await handle.send("Input.insertText", { text: "copy-probe.txt" });
    await sleep(2000);
    await key({ key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
    await sleep(3000);
    await key({ key: "a", code: "KeyA", windowsVirtualKeyCode: 65, modifiers: 2 });
    await key({ key: "c", code: "KeyC", windowsVirtualKeyCode: 67, modifiers: 2 });
    await sleep(1500);
    const got = hostClipboard();
    record("text copied in the editor reaches the host clipboard", got.includes("EDITOR-COPY-MARKER"), `host clipboard reads ${JSON.stringify(got.slice(0, 80))}`);
  } catch (e) {
    record("text copied in the editor reaches the host clipboard", false, `error: ${e.message.slice(0, 300)}`);
  }
  try {
    await typeInTerminal(handle, "echo TERMINAL-COPY-MARKER");
    await sleep(3000);
    reset();
    await palette("Terminal: Select All");
    await palette("Terminal: Copy Selection");
    const got = hostClipboard();
    record("text copied in the terminal reaches the host clipboard", got.includes("TERMINAL-COPY-MARKER"), `host clipboard reads ${JSON.stringify(got.slice(0, 80))}`);
  } catch (e) {
    record("text copied in the terminal reaches the host clipboard", false, `error: ${e.message.slice(0, 300)}`);
  }
}

/** A drag that starts on an explorer file row: what the page offers the operating system (the drop on the desktop itself cannot be driven over the DevTools Protocol). */
async function dragOutProbe(handle) {
  const probe = "drag a file out of the explorer";
  try {
    await handle.send("Page.bringToFront");
    const at = await handle.evaluate(`(() => { const r = [...document.querySelectorAll('.explorer-folders-view .monaco-list-row')].find((e) => /drop-probe-file/.test(e.textContent)); if (!r) return null; const b = r.getBoundingClientRect(); return { x: Math.round(b.left + 40), y: Math.round(b.top + b.height / 2) }; })()`);
    if (!at) return record(probe, null, "the dropped file's row is not in the explorer (the drop probe failed)");
    let intercepted;
    handle.on("Input.dragIntercepted", (p) => (intercepted = p.data));
    await handle.send("Input.setInterceptDrags", { enabled: true });
    const mouse = (type, x, y, buttons) => handle.send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons, clickCount: 1 });
    await mouse("mouseMoved", at.x, at.y, 0);
    await mouse("mousePressed", at.x, at.y, 1);
    for (let i = 1; i <= 8; i++) await mouse("mouseMoved", at.x + i * 25, at.y + i * 4, 1);
    await sleep(1000);
    await handle.send("Input.setInterceptDrags", { enabled: false });
    const mimes = (intercepted?.items ?? []).map((i) => i.mimeType);
    const download = (intercepted?.items ?? []).find((i) => /DownloadURL/i.test(i.mimeType));
    if (!intercepted) record(probe, false, "no drag started on the file row");
    else if (download) record(probe, true, `the page offers a DownloadURL payload (${String(download.data).slice(0, 120)}); delivery to the desktop is not driven by this probe`);
    else record(probe, false, `the drag started with payload types ${JSON.stringify(mimes)} and no DownloadURL, so the desktop gets nothing`);
  } catch (e) {
    record(probe, false, `error: ${e.message.slice(0, 300)}`);
  }
}

/** Opens the editor's integrated terminal and types one command, as a person does (real input over the DevTools Protocol). */
async function typeInTerminal(handle, command) {
  await handle.send("Page.bringToFront");
  const key = async (spec) => {
    await handle.send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...spec });
    if (spec.text) await handle.send("Input.dispatchKeyEvent", { type: "char", ...spec });
    await handle.send("Input.dispatchKeyEvent", { type: "keyUp", ...spec });
  };
  const terminalUp = () => handle.evaluate(`!!document.querySelector('.terminal-wrapper .xterm-helper-textarea, .xterm-helper-textarea')`).catch(() => false);
  // A click on the editor area gives the workbench the keyboard focus.
  const click = async (x, y) => {
    for (const type of ["mousePressed", "mouseReleased"]) await handle.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
  };
  await click(500, 300);
  // Ctrl+Shift+` creates a terminal; when the keys do not reach the workbench, the command palette does the same.
  await key({ key: "`", code: "Backquote", windowsVirtualKeyCode: 192, modifiers: 10 });
  // A multi-root workspace asks first in which folder the terminal starts (a multi-root window shows a folder picker): take the first.
  const asksFolder = () => handle.evaluate(`[...document.querySelectorAll('.quick-input-widget input')].some((i) => i.offsetParent !== null && /working directory/i.test(i.placeholder))`).catch(() => false);
  await until("the terminal or its folder question", async () => (await terminalUp()) || (await asksFolder()), 15_000, 500).catch(() => false);
  if (await asksFolder()) await key({ key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
  let up = await until("the terminal after Ctrl+Shift+`", terminalUp, 15_000, 500).catch(() => false);
  if (!up) {
    await key({ key: "F1", code: "F1", windowsVirtualKeyCode: 112 });
    await sleep(1500);
    await handle.send("Input.insertText", { text: "Terminal: Create New Terminal" });
    await sleep(1500);
    await key({ key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
    up = await until("the terminal after the command palette", terminalUp, 45_000, 500).catch(() => false);
  }
  if (!up) {
    await picture(handle, "no-terminal");
    throw new Error(`no terminal opened; the window shows ${JSON.stringify(await handle.evaluate(WINDOW_STATE).catch(() => null))}`);
  }
  await sleep(3000);
  await handle.send("Input.insertText", { text: command });
  await key({ key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
}

/** The msedgewebview2 processes whose command line names the data folder of any of `ids`. */
function editorWebViewProcesses(ids) {
  const pattern = ids.map((i) => `webview[\\\\/]${i}`).join("|");
  const r = spawnSync(
    "powershell",
    ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -match '${pattern}' } | ForEach-Object { $_.ProcessId }`],
    { encoding: "utf8" },
  );
  return r.stdout.split(/\s+/).filter(Boolean);
}

try {
  await until(
    "the app's connection file",
    () => {
      if (appExited) throw new GiveUp("puddle-app exited before it wrote its connection file");
      conn = JSON.parse(readFileSync(connectionFile, "utf8"));
      return conn?.url && conn?.token;
    },
    180_000,
    1000,
  );
  await until("the API", async () => (await api("GET", "/api/health")).status === 200, 60_000);
  check("the debug app starts on the Puddle host and answers its API", true, conn.url);
  uia = await Uia.start(app.pid);
  // Windows asks once to trust the app's own localhost certificate; a person answers Yes, so a poll does.
  const certificate = setInterval(() => {
    uia.call({ action: "click", window: "^Security Warning$", role: "pane", name: "Yes" }).then((r) => {
      if (r.found) note("the Windows certificate dialog for localhost: answered Yes");
    }, () => {});
  }, 2000);
  certificate.unref();

  // The first-run flow has the whole window: skip it as a person does, so the sidebar and the workspace list show.
  const first = await page(mainPort, /^http:\/\/127\.0\.0\.1:\d+\//);
  await until("the Skip setup button", () => first.evaluate(`[...document.querySelectorAll('button')].some((b) => b.textContent.trim() === 'Skip setup')`), 120_000, 500);
  await first.evaluate(`[...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Skip setup').click(); true`, true);
  // Skipping asks first: the confirmation's own Skip setup button ends the setup.
  const confirmSkip = `[...document.querySelectorAll('[role="alertdialog"] button')].find((b) => b.textContent.trim() === 'Skip setup')`;
  await until("the Skip setup confirmation", () => first.evaluate(`!!${confirmSkip}`), 30_000, 300);
  await first.evaluate(`${confirmSkip}.click(); true`, true);
  first.close();

  // The consent setting, then the choice of Microsoft's server (the API checks the consent first); updates off for the run.
  const consent = await api("PUT", "/api/consents/vscode_server", { decision: "granted", terms_version: MICROSOFT_TERMS });
  check("the consent to Microsoft's server terms is recorded", consent.status === 200, `${consent.status} ${consent.body.slice(0, 200)}`);
  const chosen = await saveGlobalSettings({ vscode_server: { server: "microsoft", telemetry: false, auto_update: false } });
  check("Microsoft's VS Code server is chosen, automatic updates off", chosen.status === 200, `${chosen.status} ${chosen.body.slice(0, 200)}`);

  // The Inbox: Microsoft's download hosts are approved once each when they first wait, for every workspace.
  approver = approveMicrosoftDownloads();

  // A workspace with no repository; the two checkouts are made in the guest below (as the browser-editor VM test does).
  const created = await api("POST", "/api/workspaces", { name: NAME, repositories: [], memory_mib: 2048 });
  check("the workspace create is accepted", created.status === 202, `${created.status} ${created.body.slice(0, 200)}`);
  let started = false;
  const running = await until(
    "the workspace to run",
    async () => {
      const w = (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.name === NAME);
      if (!w) return false;
      id = w.id;
      if (["crashed", "volume_missing"].includes(w.status)) throw new GiveUp(`the workspace is ${w.status}`);
      if (w.status === "running" && !w.busy) return w;
      if (!started && !w.busy && ["created", "stopped"].includes(w.status)) {
        started = true;
        await api("POST", `/api/workspaces/${w.id}/start`);
      }
      return false;
    },
    900_000,
    2000,
  );
  check("the workspace is running", running.status === "running", `${running.status}, image ${running.image}, id ${id}`);

  // The product's own install of the newest build comes first; wait until it is installed, running and confirmed (its cleanup
  // of the builds folder has run then) so it can neither overwrite nor delete the pinned build later.
  const builds = `/workspace/.puddle/vscode-server/servers`;
  const own = await until(
    "the editor's own install of Microsoft's newest build",
    async () => {
      const r = await guest(id, `cat ${builds}/current 2>/dev/null`, 60_000);
      const named = r.text.trim();
      if (!/^[0-9a-f]{40}$/.test(named)) return false;
      // `current` is written when the download ends; the agent then starts that build and, once it listens, writes `confirmed`
      // and prunes the builds folder (every `*.partial` and every build that is not named). Downloading the pinned build
      // before that deleted its tarball under the script (run 44080141935), so wait for the confirmation.
      const confirmed = await guest(id, `cat ${builds}/confirmed 2>/dev/null`, 60_000);
      return confirmed.text.trim() === named ? named : false;
    },
    600_000,
    5000,
  ).catch(async (err) => {
    const tail = await guest(id, "tail -n 40 /run/puddle/agent.log", 60_000);
    throw new Error(`${err.message}; the agent says:\n${tail.text}`);
  });
  note(`the editor installed Microsoft's build ${own} by itself; the run uses the pinned ${release} (${commit})`);
  // Nothing of Microsoft's was allowed by Puddle itself: the install went through on the two approvals, each named for what it is.
  const systemHosts = ((await api("GET", "/api/rule-sets")).json?.system_managed ?? []).map((h) => h.pattern);
  check(
    "Puddle allows none of Microsoft's hosts by itself",
    !systemHosts.some((p) => MICROSOFT_DOWNLOAD_HOSTS.includes(p) || /(^|\.)(visualstudio\.com|vsassets\.io)$/.test(p)),
    systemHosts.join(", "),
  );
  check(
    "the editor's own install needed one Inbox approval per download host, each named for what it is",
    MICROSOFT_DOWNLOAD_HOSTS.every((host) => approvals.filter((a) => a === `${host} (${DOWNLOAD_PURPOSE})`).length === 1) &&
      approvals.length === MICROSOFT_DOWNLOAD_HOSTS.length,
    approvals.join("; "),
  );

  // Pinned build, the test extension and two checkouts, put on the volume as root; then a restart starts the pinned build.
  const files = ["package.json", "extension.js"].map((name) => [name, readFileSync(join(here, "fixtures", "canary-secret", name)).toString("base64")]);
  const data = `/workspace/.puddle/vscode-server`;
  const extension = `${data}/extensions/puddle-test.canary-secret-0.0.1`;
  const registry = JSON.stringify([
    {
      identifier: { id: "puddle-test.canary-secret" },
      version: "0.0.1",
      location: { $mid: 1, path: extension, scheme: "file" },
      relativeLocation: "puddle-test.canary-secret-0.0.1",
      metadata: {},
    },
  ]);
  const setup = [
    "set -eu",
    `builds=${builds}; commit=${commit}; tmp=$builds/$commit.tar.gz.partial`,
    ...fetchPinned(),
    `ls -l "$tmp"`,
    `rm -rf "$builds/$commit.partial" "$builds/$commit"`,
    `mkdir "$builds/$commit.partial"`,
    `tar -xzf "$tmp" -C "$builds/$commit.partial" --strip-components=1`,
    `rm -f "$tmp"`,
    `[ -f "$builds/$commit.partial/bin/code-server" ]`,
    `mv "$builds/$commit.partial" "$builds/$commit"`,
    `: > "$builds/$commit/.puddle-installed"`,
    `printf '%s' "$commit" > "$builds/current"`,
    `mkdir -p ${extension}`,
    ...files.map(([name, b64]) => `printf '%s' '${b64}' | base64 -d > ${extension}/${name}`),
    // The server lists the extensions of its default profile in extensions.json; a folder alone is not read as installed.
    `printf '%s' '${registry}' > ${data}/extensions/extensions.json`,
    `cd /workspace`,
    "[ -d api/.git ] || git init -q api",
    "[ -d web/.git ] || git init -q web",
    `if id agent >/dev/null 2>&1; then chown -R agent:agent ${data}/extensions api web; fi`,
    "rm -f /tmp/canary-secret.log",
    "echo pinned-installed",
  ].join("\n");
  const installed = await guest(id, setup, 900_000);
  check("the pinned build, the test extension and two checkouts are on the volume", installed.code === 0 && installed.text.includes("pinned-installed"), installed.text.slice(-1200));
  for (const step of ["stop", "start"]) {
    const reply = await api("POST", `/api/workspaces/${id}/${step}`);
    check(`the workspace takes ${step}`, reply.status === 202 || reply.status === 200, `${reply.status} ${reply.body.slice(0, 160)}`);
    await until(
      `the workspace to finish ${step}`,
      async () => {
        const w = (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.id === id);
        return w && !w.busy && w.status === (step === "stop" ? "stopped" : "running") ? w : false;
      },
      300_000,
      2000,
    );
  }
  // The server's own answer to /version when it gives one, else its process list: the pinned build's folder is in its command line.
  const running_build = async () => {
    const r = await guest(id, `ps -eo args= | grep -F 'servers/${commit}/' | grep -v grep | head -n 1 | cut -c1-200`, 60_000);
    return r.text.trim();
  };
  const serving = await until("the editor server to run the pinned build", async () => (await running_build()) || false, 180_000, 3000).catch(() => false);
  check("the editor server in the guest runs Microsoft's pinned build", Boolean(serving), `process: ${serving}; /version says ${await serverNow()}; pinned ${commit}`);

  // 1. Open the window from the Connect step: one explorer root per checkout.
  await connectFromTheMainWindow();
  const editor = await page(editorPort, /^https?:\/\/[^/]*\.localhost:\d+\//, 180_000);
  const opened = await explorerOf(editor, "first-open");
  await picture(editor, "first-open");
  const roots = opened.rows.filter((r) => r.level === "1").map((r) => r.name);
  // The editor opens the volume root as a plain folder: the checkouts are its top rows (beside `.puddle`).
  check("the window shows both checkouts at the top of the volume root", ["api", "web"].every((n) => roots.includes(n)), JSON.stringify(opened.rows));
  check("the window opened the volume root as a plain folder", /folder=\/workspace$/.test(opened.where.search), JSON.stringify(opened.where));

  // 2. The test extension stores its session in the editor's secret storage when it first runs.
  const stored = await until("the canary session to be stored", async () => (await canaryLog()).match(/ stored (canary-\S+)/)?.[1] ?? false, 120_000, 3000).catch(() => undefined);
  check("the test extension stored a canary session in secret storage", stored !== undefined, (await canaryLog()).slice(-300));
  editor.close();

  // 3. Close the window the way the close button does, then open it again from the Connect step.
  const closed = spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(here, "window-close.ps1"), "-Title", `^${NAME} - `], { encoding: "utf8" });
  check("the editor window is closed like the close button", closed.status === 0, closed.stdout.trim());
  await until("the editor window to be gone", async () => !(await pageTarget(editorPort, /\.localhost:\d+\//).catch(() => undefined)), 60_000, 1000).catch(() => {});
  // The shell's last-window hook ends the extension hosts; wait for that, or the reopen could meet the old host.
  await sleep(10_000);
  await connectFromTheMainWindow();
  const again = await page(editorPort, /^https?:\/\/[^/]*\.localhost:\d+\//, 180_000);
  const reopened = await explorerOf(again, "reopen");
  await picture(again, "reopen");
  const kept = await until("the extension host of the reopened window to read its secret", async () => (await canaryLog()).split("\n").find((l) => / found /.test(l)) ?? false, 180_000, 3000).catch(() => undefined);
  check("the reopened window's extension finds the same session in secret storage (still signed in)", kept?.includes(` found ${stored} `) === true, (await canaryLog()).slice(-400));
  const rootsAgain = reopened.rows.filter((r) => r.level === "1").map((r) => r.name);
  check("the reopened window shows the same top rows", JSON.stringify(rootsAgain) === JSON.stringify(roots), JSON.stringify(reopened.rows));
  await downloadFromTheWindow(again);
  again.close();


  // 4. Three workspaces, three editor windows at once. The first is open from step 3.
  const more = [
    { name: "msedit2", checkouts: ["alpha", "beta"] },
    { name: "msedit3", checkouts: ["gamma", "delta"] },
  ];
  const all = [{ name: NAME, id, checkouts: ["api", "web"], window: await editorOf(id, 0), slot: 0 }];
  for (const [i, w] of more.entries()) {
    w.id = await createRunning(w.name);
    const dir = await waitOwnInstall(w.id);
    const put = await putPinned(w.id, dir, w.checkouts);
    check(`${w.name}: the pinned build and its checkouts are on the volume`, put.code === 0 && put.text.includes("pinned-installed"), put.text.slice(-1200));
    await restart(w.id);
    await connectFromTheMainWindow(w.name);
    w.slot = i + 1;
    w.window = await editorOf(w.id, w.slot);
    all.push(w);
  }
  check("three workspaces have three different ids", new Set(all.map((w) => w.id)).size === 3, JSON.stringify(all.map((w) => w.id)));
  for (const w of all) {
    const shown = await explorerOf(w.window, `${w.name}-window`);
    await picture(w.window, `${w.name}-roots`);
    const rootNames = shown.rows.filter((r) => r.level === "1").map((r) => r.name);
    const others = all.filter((o) => o !== w).flatMap((o) => o.checkouts);
    check(`${w.name}: its window shows its own checkouts and no other workspace's`, w.checkouts.every((n) => rootNames.includes(n)) && !others.some((n) => rootNames.includes(n)), JSON.stringify(shown.rows));
    check(`${w.name}: its window is on its own origin`, shown.where.href.includes(`${w.id}.localhost`), shown.where.href);
  }
  // A command typed in each window's terminal runs in that window's own guest.
  for (const w of all) {
    await typeInTerminal(w.window, `echo "$(hostname) ${w.name}" > /tmp/window-who`);
  }
  const hostnames = [];
  for (const w of all) {
    const said = await until(`the command typed in ${w.name}'s window to run in its guest`, async () => (await guest(w.id, "cat /tmp/window-who 2>/dev/null", 60_000)).text.trim() || false, 120_000, 3000).catch(() => "");
    const own = (await guest(w.id, "hostname", 60_000)).text.trim();
    hostnames.push(own);
    check(`${w.name}: the window's terminal ran in its own guest (hostname ${own})`, said === `${own} ${w.name}`, JSON.stringify(said));
  }
  check("the three guests have three different hostnames", new Set(hostnames).size === 3, JSON.stringify(hostnames));
  // The transfer probes leave the first window's editor and terminal in odd states, so they run after its own checks.
  await transferProbes(all[0].window);

  // Closing all three windows: no editor WebView2 process of these workspaces, no extension host in any guest.
  for (const w of all) w.window.close();
  for (const w of all) {
    const closedOne = spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(here, "window-close.ps1"), "-Title", `^${w.name} - `], { encoding: "utf8" });
    check(`${w.name}: the editor window is closed like the close button`, closedOne.status === 0, closedOne.stdout.trim());
  }
  const left = await until("no editor WebView2 process of the three workspaces", () => editorWebViewProcesses(all.map((w) => w.id)).length === 0, 90_000, 2000).then(
    () => [],
    () => editorWebViewProcesses(all.map((w) => w.id)),
  );
  check("after closing all three windows no editor WebView2 process remains", left.length === 0, `pids ${left.join(",")}`);
  for (const w of all) {
    const hosts = async () => (await guest(w.id, "ps -eo args= | grep -c '[e]xtensionHost'", 60_000)).text.trim();
    const ended = await until(`the extension hosts of ${w.name} to end`, async () => (await hosts()) === "0", 90_000, 3000).then(() => true, () => false);
    check(`${w.name}: its guest has no extension host left`, ended, `extensionHost processes: ${await hosts()}`);
  }

  // 5. The editor update against Microsoft's real server. Automatic updates are on for this workspace only: it starts on the
  // pinned (older) build, the agent looks a minute after the server starts and stages Microsoft's newest build beside it.
  const newest = await fetch("https://update.code.visualstudio.com/api/latest/server-linux-x64-web/stable", { signal: AbortSignal.timeout(30_000) }) // fetch-ok: Microsoft's update service, not the app's API
    .then((r) => r.json())
    .then((j) => j.version)
    .catch(() => undefined);
  if (!/^[0-9a-f]{40}$/.test(newest ?? "")) {
    check("Microsoft's update service names the newest build", false, String(newest));
  } else if (newest === commit) {
    note(`the editor update is not run: the pinned build ${commit} is Microsoft's newest, so nothing newer can be staged`);
  } else {
    for (const w of all) await api("POST", `/api/workspaces/${w.id}/stop`);
    for (const w of all) await until(`${w.name} to stop`, async () => (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.id === w.id)?.status === "stopped", 120_000, 2000).catch(() => {});
    const updatesOn = await saveGlobalSettings({ vscode_server: { auto_update: true } });
    check("automatic editor updates are switched on for the update run", updatesOn.status === 200, `${updatesOn.status} ${updatesOn.body.slice(0, 200)}`);
    const UPD = "msupdate";
    const upd = { name: UPD, checkouts: ["alpha", "beta"] };
    upd.id = await createRunning(UPD);
    const dir = await waitOwnInstall(upd.id);
    const put = await putPinned(upd.id, dir, upd.checkouts, true);
    check(`${UPD}: the pinned build, the test extension and its checkouts are on the volume`, put.code === 0 && put.text.includes("pinned-installed"), put.text.slice(-1200));
    await restart(upd.id);
    const pointerOf = async (name) => (await guest(upd.id, `cat ${dir}/${name} 2>/dev/null; true`, 60_000)).text.trim();
    const foldersOf = async () => (await guest(upd.id, `ls ${dir} | grep -E '^[0-9a-f]{40}$' | sort`, 60_000)).text.split(/\s+/).filter(Boolean);
    const runningCommit = async () => (await guest(upd.id, `ps -eo args= | grep -oE 'servers/[0-9a-f]{40}/' | head -n 1`, 60_000)).text.trim();
    const editorOf5 = async () => {
      const pattern = new RegExp(`^https?://${upd.id}\\.localhost:\\d+/`);
      const target = await until(`the editor window of ${UPD}`, async () => {
        for (let k = 0; k < 4; k++) {
          const t = await pageTarget(editorPort + 2 * k, pattern).catch(() => undefined);
          if (t) return t;
        }
        return false;
      }, 240_000, 1000);
      return connect(target.webSocketDebuggerUrl);
    };
    const closeWindow = () => spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(here, "window-close.ps1"), "-Title", `^${UPD} - `], { encoding: "utf8" });

    const onPinned = await until("the editor server to run the pinned build", async () => (await runningCommit()) === `servers/${commit}/`, 180_000, 3000).then(() => true, () => false);
    check(`${UPD}: the workspace starts on the pinned build, older than Microsoft's newest`, onPinned && (await pointerOf("current")) === commit, `current ${await pointerOf("current")}, pinned ${commit}, newest ${newest}`);

    // A window open: it counts as connected for the workspace.
    await connectFromTheMainWindow(UPD);
    const win = await editorOf5();
    await explorerOf(win, `${UPD}-first-open`);
    const session = await until("the canary session to be stored", async () => (await canaryLogOf(upd.id)).match(/ stored (canary-\S+)/)?.[1] ?? false, 120_000, 3000).catch(() => undefined);
    check(`${UPD}: the test extension stored a canary session in secret storage`, session !== undefined, (await canaryLogOf(upd.id)).slice(-300));

    // The agent stages the newest build beside the running one.
    const staged = await until("the agent to stage a newer build", async () => {
      const s = await pointerOf("staged");
      return /^[0-9a-f]{40}$/.test(s) && s !== commit ? s : false;
    }, 900_000, 10_000).catch(async (err) => {
      const tail = await guest(upd.id, "tail -n 40 /run/puddle/agent.log", 60_000);
      note(`${err.message}; the agent says:\n${tail.text}`);
      return undefined;
    });
    check(`${UPD}: the agent staged Microsoft's newest build beside the pinned one`, staged !== undefined && (await foldersOf()).includes(staged), `staged ${staged}, newest ${newest}, folders ${(await foldersOf()).join(",")}`);
    if (staged !== undefined && staged !== newest) note(`the staged build ${staged} is not the newest ${newest} (Microsoft shipped in between)`);

    // With the window open the host asks every 5 minutes and is refused: wait longer than one round and see nothing switched.
    let switchedWhileOpen = "";
    for (let waited = 0; waited < 390_000 && !switchedWhileOpen; waited += 30_000) {
      await sleep(30_000);
      const now = await pointerOf("current");
      if (now !== commit) switchedWhileOpen = now;
    }
    const stillOpen = await win.evaluate("document.querySelectorAll('.monaco-workbench').length > 0").catch(() => false);
    check(`${UPD}: with a window open the staged build is not switched to`, switchedWhileOpen === "" && (await runningCommit()) === `servers/${commit}/` && stillOpen, `current ${await pointerOf("current")}, running ${await runningCommit()}, window up ${stillOpen}`);
    win.close();

    // The window closes; the host's next ask switches.
    const closedAt = Date.now();
    const closedUpd = closeWindow();
    check(`${UPD}: the editor window is closed like the close button`, closedUpd.status === 0, closedUpd.stdout.trim());
    await sleep(10_000);
    const switched = await until("the host to switch to the staged build", async () => ((await pointerOf("current")) === staged ? true : false), 600_000, 10_000).then(() => true, () => false);
    check(`${UPD}: after the window closed the editor switched to the staged build`, switched, `current ${await pointerOf("current")}, staged ${staged}, after ${Math.round((Date.now() - closedAt) / 1000)} s`);
    const confirmedNew = await until("the new build to accept a connection", async () => ((await pointerOf("confirmed")) === staged ? true : false), 180_000, 5000).then(() => true, () => false);
    const oldGone = await until("the old build to be deleted", async () => !(await foldersOf()).includes(commit) && (await pointerOf("previous")) === "", 120_000, 5000).then(() => true, () => false);
    check(`${UPD}: the old build is deleted once the new one accepted a connection`, confirmedNew && oldGone, `confirmed ${await pointerOf("confirmed")}, previous '${await pointerOf("previous")}', folders ${(await foldersOf()).join(",")}`);
    check(`${UPD}: the editor server runs the new build`, (await runningCommit()) === `servers/${staged}/`, `running ${await runningCommit()}; /version says ${(await guest(upd.id, "curl -s --max-time 3 http://127.0.0.1:41337/version", 60_000)).text.trim()}`);

    // The window opened again runs the new build and still finds the same session.
    await sleep(10_000);
    await connectFromTheMainWindow(UPD);
    const win2 = await editorOf5();
    const rows = await explorerOf(win2, `${UPD}-reopen`);
    await picture(win2, `${UPD}-reopen`);
    const seen = await win2.evaluate(`[...performance.getEntriesByType('resource')].map((e) => e.name).join(' ').includes('${staged}') || document.documentElement.innerHTML.includes('${staged}')`).catch(() => false);
    check(`${UPD}: the reopened window runs the new build`, seen === true, JSON.stringify(rows.where));
    const found = await until("the extension host of the reopened window to read its secret", async () => (await canaryLogOf(upd.id)).split("\n").find((l) => / found /.test(l)) ?? false, 180_000, 3000).catch(() => undefined);
    check(`${UPD}: the reopened window finds the same session in secret storage`, found?.includes(` found ${session} `) === true, (await canaryLogOf(upd.id)).slice(-400));

    const dump = await guest(upd.id, `cd ${dir}; ls -la; for f in current previous confirmed staged rejected; do echo "== $f"; cat $f 2>&1; echo; done; ps -eo pid,etime,args | grep -E 'code-server|server-main|node' | grep -v grep | cut -c1-220; tail -n 120 /run/puddle/agent.log`, 60_000).catch(() => ({ text: "" }));
    writeFileSync(join(out, "update-guest.txt"), dump.text);
    win2.close();
    closeWindow();
    all.push(upd);
  }

  // Stop the workspaces, as the user does at the end (the data folder is a temp one and goes with the runner).
  for (const w of all) await api("POST", `/api/workspaces/${w.id}/stop`);
} catch (err) {
  check("the run ran to the end", false, String(err?.stack ?? err));
} finally {
  await approver?.stop().catch(() => {});
  writeFileSync(join(out, "app.log"), appLog);
  if (id) {
    const logs = await guest(
      id,
      "tail -n 60 /run/puddle/agent.log; grep -rn -i canary /workspace/.puddle/vscode-server/server-data/data/logs 2>/dev/null | tail -n 20 | cut -c1-300; ls -la /workspace/.puddle/vscode-server/extensions; for f in $(find /workspace/.puddle/vscode-server/server-data -name '*.log' 2>/dev/null | sort | tail -n 8); do echo \"== $f\"; tail -n 30 \"$f\"; done; echo == canary; cat /tmp/canary-secret.log 2>/dev/null; true",
      60_000,
    ).catch(() => ({ text: "" }));
    writeFileSync(join(out, "guest-logs.txt"), logs.text);
  }
  uia?.close();
  if (!appExited) spawnSync("taskkill", ["/PID", String(app.pid), "/T", "/F"], { stdio: "ignore" });
}

if (failures.length > 0) {
  console.error(`\n${failures.length} check(s) failed: ${failures.join("; ")}`);
  process.exit(1);
}
console.log("\nall checks passed");
// The app's microVM processes outlive it and hold its output pipes, and the event loop waits for those: exit by hand
// (the run that passed every check sat 48 more minutes until the step timeout).
process.exit(0);
