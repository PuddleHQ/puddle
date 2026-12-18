// SPDX-License-Identifier: AGPL-3.0-or-later
// The "usable" run (install, create, approve, edit, build, push), with no person: the installed,
// release build of the app on Windows, driven through the REST API its own screens call, with real
// virtual machines and a real Git forge (the lab's, see below).
//
//   1. an SSH remote is refused with the explicit message;
//   2. a workspace is created from the lab forge's private repository (its root is in the machine's
//      certificate store, like a company root); every request the workspace raises is approved the way
//      the inbox does it, `POST /api/pending/{id}/approve`;
//   3. the browser editor opens in its own window (a top-level window titled "<name> - Puddle" appears)
//      and its server runs in the guest;
//   4. a real `apt-get install nodejs npm` (approved in the inbox) and a real `npm run build` and
//      `npm test` run in the workspace's checkout;
//   5. `git push` from the workspace reaches the forge with the credential Puddle injects, the author
//      is the identity's, and the guest, the audit log and the API never hold the token;
//   6. the first run's "Copy report" puts the system check's report on the Windows clipboard;
//   7. the workspace's Terminal tab opens a shell: `whoami; pwd; sudo -n true && echo sudo-ok`, typed
//      with real keys, reads `agent`, the start folder and `sudo-ok`, and no error page shows; the page
//      itself is read over DevTools (terminal-render.mjs): emulator sized, stylesheet applied, terminal
//      font, ANSI colours unlike the default text, a mouse drag selects, no CSP or stylesheet error;
//   8. the close button hides the window in the tray, with exactly one Windows notification however
//      often it is pressed, and a heartbeat the guest writes every half second has no gap over 2 s
//      while the window is hidden, a stall of the whole runner aside;
//   9. a new request makes no notification while the window is in front, and exactly one, naming the
//      workspace and the host, while it is minimized;
//      (a create of 20 s or more: no "ready" notification with the window in front or with Settings >
//      Notifications' 'workspace ready' off, exactly one, "<name> is ready", while it is minimized);
//  10. Activity's "Export" saves a .jsonl file in Downloads, one valid JSON record a line;
//  11. the close button still hides the window when the page failed to load (broken-page.mjs refuses
//      every request and reloads, so the window shows the browser's error page);
//  12. the tray's workspace submenu on the running workspace: Stop stops it, Start runs it again and Open editor
//      opens one more editor window (chosen with a real right click on the tray icon);
//  13. a tray entry that fails (Start on the stopped workspace, chosen while a reclaim of its disk keeps it busy)
//      shows exactly one Windows notification, "Could not start <name>", that says the workspace is busy;
//  14. a confirmed restore (a backup uploaded and applied through the API) restarts the app: the new
//      puddle-app process outlives the old one and shows its main window (restart-after-restore.mjs);
//  15. the tray's "Quit Puddle" with the workspace running leaves no `puddle-app`, `puddle` or `msb` process
//      within 90 s, and a new start lists the workspace as stopped.
// Steps 7 to 15 run in the direct run only (below): the shell does not change behind a proxy.
//
// Windows notifications are read from the Action Center's history for the app's AppUserModelID (the
// Start menu shortcut's, the `identifier` in tauri.conf.json), and the window's buttons are pressed with
// the messages its title bar sends (desktop.ps1).
//
// Why UI Automation (uia.mjs) and not the DevTools Protocol like smoke.mjs (the Terminal tab's rendering
// check alone uses a DevTools port, opened by a WebView2 policy value, see terminal-render.mjs): a release build has no
// debugging port (the shell honours PUDDLE_APP_DEBUG_PORT in debug builds only, and WebView2 ignores its
// environment variable once the API sets arguments, which wry always does), and the MSI holds a release
// build. So the real window is clicked the way a person does it: the first-run steps, the create form,
// the inbox's Allow, the Connect step and the editor window's content. The REST API still sets up what a
// person would paste (the token, the identity), asks for what no screen shows (the ids, the guest) and
// retries the clone. Plain Node 24, no packages.
//
// The lab forge runs as a child of this script, not of an earlier workflow step: a step's background
// processes do not outlive it on the runner. Its root goes into the machine's store before the app starts
// (the app reads the store then), like a company root.
//
// Behind the company network: with USABLE_COMPANY_LAB_BIN set (`puddle-lab`, and PUDDLE_MITMDUMP_BIN for
// it) the same run happens on a machine whose only way out is the lab's company proxy, set up the way a
// company sets up a Windows computer: a PAC file as the user's automatic proxy configuration script (the
// registry value Windows settings write), and one proxy behind it that wants the Windows sign-in (NTLM,
// answered through SSPI as the signed-in user) and inspects every TLS connection with a root of its own,
// which sits in the machine's certificate store. Squid has no Windows build, so this proxy is the lab's
// NTLM-demanding interceptor (puddle-lab --interceptor-ntlm). The same checks run, plus checks that the
// workspace's traffic went through that proxy: the app's network-health report names the PAC, the NTLM
// sign-in and the company root, and the proxy's own log holds the sign-in and the decrypted Git requests.
//
// Environment: USABLE_LAB_BIN (`puddle-lab-forgejo`; PUDDLE_FORGEJO_BIN names the forge program it runs),
// USABLE_FORGE_NAME (a name the hosts file points at this machine), PUDDLE_INSTALL_DIR (default
// %LOCALAPPDATA%\Programs\Puddle), USABLE_OUT (a folder for screenshots and logs; default a temp one).
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { Worker } from "node:worker_threads";
import { fileURLToPath } from "node:url";
import { Uia } from "./uia.mjs";
import { onChildEnd } from "./child-end.mjs";
import { GiveUp, until } from "./poll.mjs";
import { debugPortPolicy, inspectContextMenu, inspectTerminal } from "./terminal-render.mjs";
import { breakThePage } from "./broken-page.mjs";
import { apiCall } from "./api-call.mjs";
import { restartAfterRestore } from "./restart-after-restore.mjs";
import { browserSurvivesQuit } from "./browser-survives-quit.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const local = process.env.LOCALAPPDATA;
if (!local) throw new Error("LOCALAPPDATA is not set: this runs on Windows");
const installDir = process.env.PUDDLE_INSTALL_DIR ?? join(local, "Programs", "Puddle");
const dataDir = join(local, "puddle");
const out = process.env.USABLE_OUT ?? join(tmpdir(), "puddle-usable");
mkdirSync(out, { recursive: true });
if (!process.env.USABLE_LAB_BIN || !process.env.USABLE_FORGE_NAME) throw new Error("set USABLE_LAB_BIN and USABLE_FORGE_NAME");
const forge = process.env.USABLE_FORGE_NAME;
// The lab forge's account and repository (crates/puddle-e2e/src/bin/puddle-lab-forgejo.rs).
const httpsUrl = `https://${forge}/acme/app.git`;
const sshUrl = `git@${forge}:acme/app.git`;
const WORKSPACE = "usable";

const companyLabBin = process.env.USABLE_COMPANY_LAB_BIN;
const company = Boolean(companyLabBin);
const failures = [];
function check(name, ok, detail = "") {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(name);
}
function note(text) {
  console.log(`     ${text}`);
}

// ---- the lab forge ----------------------------------------------------------------------------------

const infoFile = join(out, "forgejo.json");
const stopFile = join(out, "forgejo.stop");
const lab = spawn(process.env.USABLE_LAB_BIN, ["--name", forge, "--port", "443", "--info", infoFile, "--stop", stopFile], { stdio: ["ignore", "ignore", "pipe"] });
let labLog = "";
lab.stderr.on("data", (c) => (labLog += c));
let labExited = false;
onChildEnd(lab, () => (labExited = true));
let info;
let rootStored = false;
async function startForge() {
  info = await until(
    "the lab forge's info file",
    () => {
      if (labExited) throw new GiveUp(`the lab forge exited: ${labLog}`);
      return JSON.parse(readFileSync(infoFile, "utf8"));
    },
    180_000,
    500,
  );
  // LocalMachine\Root takes no dialog (the runner is an administrator).
  const added = spawnSync("certutil", ["-addstore", "-f", "Root", info.root_pem], { encoding: "utf8" });
  rootStored = added.status === 0;
  note(`lab root in the machine's store: ${rootStored} ${rootStored ? "" : added.stdout}`);
  if (!rootStored) throw new Error("the lab root could not be added to the store");
}
function stopForge() {
  if (!info) return;
  writeFileSync(stopFile, "stop");
  if (rootStored) spawnSync("certutil", ["-delstore", "Root", "Puddle lab Forgejo root"], { stdio: "ignore" });
}

// ---- the company network (company mode only) ---------------------------------------------------------

const companyInfoFile = join(out, "company-lab.json");
const companyStopFile = join(out, "company-lab.stop");
const INTERNET_SETTINGS = String.raw`HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings`;
let companyLab;
let companyLabLog = "";
let companyLabExited = false;
let companyInfo;
let companyRootStored = false;
let pacSet = false;
/**
 * The lab's company proxy, its root in the machine's store and its PAC file as the user's automatic
 * configuration script, all before the app starts (it reads the store and the settings then).
 */
async function startCompanyNetwork() {
  // The proxy resolves the forge's name through the machine's hosts file, like the app.
  companyLab = spawn(companyLabBin, ["--interceptor-ntlm", "--pac", "--info", companyInfoFile, "--stop", companyStopFile], { stdio: ["ignore", "ignore", "pipe"], env: process.env });
  companyLab.stderr.on("data", (c) => (companyLabLog += c));
  onChildEnd(companyLab, () => (companyLabExited = true));
  companyInfo = await until(
    "the company lab's info file",
    () => {
      if (companyLabExited) throw new GiveUp(`the company lab exited: ${companyLabLog}`);
      return JSON.parse(readFileSync(companyInfoFile, "utf8"));
    },
    180_000,
    500,
  );
  const added = spawnSync("certutil", ["-addstore", "-f", "Root", companyInfo.interceptor.ca], { encoding: "utf8" });
  companyRootStored = added.status === 0;
  if (!companyRootStored) throw new Error(`the company root could not be added to the store: ${added.stdout}`);
  const set = spawnSync("reg", ["add", INTERNET_SETTINGS, "/v", "AutoConfigURL", "/t", "REG_SZ", "/d", companyInfo.pac.url, "/f"], { encoding: "utf8" });
  pacSet = set.status === 0;
  if (!pacSet) throw new Error(`the PAC address could not be set: ${set.stdout} ${set.stderr}`);
  note(`company network: proxy ${companyInfo.interceptor.proxy_url} (NTLM, inspects TLS), PAC ${companyInfo.pac.url}, root in the machine's store`);
}
function stopCompanyNetwork() {
  if (pacSet) spawnSync("reg", ["delete", INTERNET_SETTINGS, "/v", "AutoConfigURL", "/f"], { stdio: "ignore" });
  if (!companyLab) return;
  writeFileSync(companyStopFile, "stop");
  if (companyRootStored) spawnSync("certutil", ["-delstore", "Root", "Puddle lab interceptor root"], { stdio: "ignore" });
}
function companyLog() {
  try {
    return readFileSync(companyInfo.interceptor.log, "utf8");
  } catch (err) {
    return `no company proxy log: ${err.message}`;
  }
}

// ---- the installed app ------------------------------------------------------------------------------

await startForge().catch((err) => {
  console.error(`FAIL the lab forge did not start: ${err}`);
  process.exit(1);
});

if (company) {
  await startCompanyNetwork().catch((err) => {
    console.error(`FAIL the company network did not start: ${err}\n${companyLabLog}`);
    stopCompanyNetwork();
    stopForge();
    process.exit(1);
  });
}

// A release build has no DevTools port; the WebView2 policy for additional browser arguments gives the
// installed app one, which the Terminal tab's rendering check reads (terminal-render.mjs). The value is
// removed at the end.
const DEBUG_PORT = 9223;
// With no start folder and one repository, a new terminal starts in that repository (the lab repository is cloned as app).
const REPO_FOLDER = "/workspace/app";
try {
  debugPortPolicy(DEBUG_PORT);
} catch (err) {
  console.log(`     no DevTools policy: ${err.message}`);
}

const connectionFile = join(dataDir, "api.json");
const appExe = join(installDir, "puddle-app.exe");
let app;
let appLog = "";
let appExited = false;
/** Starts the installed app, as the Start menu does; its log joins `appLog`. */
function launchApp() {
  const child = spawn(appExe, [], { stdio: ["ignore", "inherit", "pipe"] });
  child.stderr.on("data", (chunk) => {
    appLog += chunk;
    process.stderr.write(chunk);
  });
  onChildEnd(child, (code) => {
    if (child === app) appExited = true;
    console.log(`puddle-app ${child.pid} exited (${code})`);
  });
  app = child;
  appExited = false;
}
launchApp();

let conn;
let uia;
let certificate;

/** Reads the connection file the app writes at start until its API answers; `exited` says when to stop waiting. */
async function connectToApp() {
  conn = undefined;
  await until(
    "the installed app's connection file",
    async () => {
      if (appExited) throw new GiveUp("puddle-app exited before it wrote its connection file");
      const read = JSON.parse(readFileSync(connectionFile, "utf8"));
      if (!read?.url || !read?.token) return false;
      conn = read;
      return (await api("GET", "/api/health")).status === 200;
    },
    180_000,
    1000,
  );
}

/** The app's REST API, as its screens call it. */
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

// ---- the guest, through the installed runtime's own msb -----------------------------------------

const msbEnv = {
  ...process.env,
  MSB_PATH: join(installDir, "runtime", "msb.exe"),
  MSB_HOME: join(dataDir, "msb"),
  MSB_CONFIG_PATH: join(dataDir, "msb", "config.json"),
};

/** A command in the guest, as root or as the session user `agent` (the user a terminal opens as). */
function guest(id, script, { root = false, within = 600_000 } = {}) {
  const wrapper = root
    ? 'exec sh -c "$1"'
    : 'if id agent >/dev/null 2>&1; then exec runuser -u agent -- sh -c "$1"; else exec sh -c "$1"; fi';
  const child = spawn(msbEnv.MSB_PATH, ["exec", id, "--", "sh", "-c", wrapper, "_", script], { env: msbEnv, stdio: ["ignore", "pipe", "pipe"] });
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

// ---- the inbox ------------------------------------------------------------------------------------

const approved = [];

/** The hosts this run's workspace is meant to reach: the lab forge and the distribution's package archive. */
const expectedHost = (host) => host === forge || /(^|\.)debian\.org$/.test(host) || /(^|\.)fastly(dns)?\.net$/.test(host);

/** Approves the expected pending requests, as the inbox's Allow does (others stay for the user); how many. */
async function approvePending(what) {
  const pending = (await api("GET", "/api/pending")).json?.requests ?? [];
  const open = pending.filter((r) => r.state === "requested");
  for (const row of open.filter((r) => !expectedHost(r.host))) {
    if (!approved.includes(`left: ${row.host}`)) {
      approved.push(`left: ${row.host}`);
      note(`not approved (not a host of this run): ${row.host} for ${row.workspace}`);
    }
  }
  for (const row of open.filter((r) => expectedHost(r.host))) {
    const reply = await api("POST", `/api/pending/${row.id}/approve`, {});
    approved.push(`${row.host} for ${row.workspace}`);
    note(`approved in the inbox (${what}): ${row.host} for ${row.workspace} -> ${reply.status}`);
  }
  return open.filter((r) => expectedHost(r.host)).length;
}

/**
 * A command in the guest that reaches hosts nobody has allowed yet. A request that waits for approval
 * is refused to the tool at once (a 403), so the attempt fails; the user approves it in the inbox and
 * runs the command again, as here, until it passes or the tries are used.
 */
async function runApproving(what, id, script, { root = false, ok, tries = 8, within = 600_000 }) {
  let last;
  for (let attempt = 1; attempt <= tries; attempt++) {
    last = await guest(id, script, { root, within });
    if (ok(last)) return { ...last, attempts: attempt };
    const until = Date.now() + 10_000;
    while (Date.now() < until && (await approvePending(what)) === 0) await sleep(1000);
  }
  return { ...last, attempts: tries };
}

// ---- windows and the screen -----------------------------------------------------------------------

const windowScript = join(out, "windows.ps1");
writeFileSync(
  windowScript,
  `Add-Type @"
using System; using System.Collections.Generic; using System.Text; using System.Runtime.InteropServices;
public class Wins {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  public static List<string> All() {
    var l = new List<string>();
    EnumWindows((h, _) => { uint pid; GetWindowThreadProcessId(h, out pid); var s = new StringBuilder(512); GetWindowText(h, s, 512);
      if (IsWindowVisible(h) && s.Length > 0) l.Add(pid + "\\t" + s); return true; }, IntPtr.Zero);
    return l;
  }
}
"@
[Wins]::All()
`,
);
/** The titles of the visible top-level windows of the app. */
function appWindows() {
  const ps = spawnSync("powershell", ["-NoProfile", "-File", windowScript], { encoding: "utf8" });
  return (ps.stdout ?? "")
    .split(/\r?\n/)
    .map((line) => line.split("\t"))
    .filter(([pid, title]) => Number(pid) === app.pid && title)
    .map(([, title]) => title);
}

let shots = 0;
function screenshot(name) {
  const file = join(out, `${String(++shots).padStart(2, "0")}-${name}.png`);
  spawnSync(
    "powershell",
    [
      "-NoProfile",
      "-Command",
      `Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b = [System.Windows.Forms.SystemInformation]::VirtualScreen; ` +
        `$bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height; $g = [System.Drawing.Graphics]::FromImage($bmp); ` +
        `$g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); $bmp.Save('${file}')`,
    ],
    { stdio: "ignore" },
  );
}

/** The tail of the lab forge's own log, for a step that cannot reach it. */
function forgeLog() {
  try {
    return readFileSync(join(dirname(info.root_pem), "forgejo.log"), "utf8").split("\n").slice(-15).join(" | ").slice(-900);
  } catch (err) {
    return `no forge log: ${err.message}`;
  }
}

/** Waits until the workspace has nothing in hand (a clone, a start): other calls refuse while it is busy. */
const idle = (id) =>
  until(
    `workspace ${id} to be idle`,
    async () => {
      const w = (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.id === id);
      return w && !w.busy ? w : false;
    },
    300_000,
    2000,
  );

// ---- the real window ------------------------------------------------------------------------------

const MAIN = "^(?!usable - )"; // the app's main window; the editor's window is "<name> - Puddle"
const EDITOR = `^${WORKSPACE} - `;
const inMain = (role, name) => ({ window: MAIN, role, name });
const heading = (name) => ({ window: MAIN, localized: "heading", name });
let dumps = 0;

/** One thing a person does in the window; a failure leaves the window's tree and a screenshot behind. */
async function step(what, action) {
  try {
    const result = await action();
    check(what, true);
    return result;
  } catch (err) {
    const lines = await uia.dump(".").catch((e) => [`dump failed: ${e}`]);
    writeFileSync(join(out, `uia-tree-${String(++dumps).padStart(2, "0")}.txt`), lines.join("\n"));
    screenshot("uia-failure");
    throw new Error(`${what}: ${err.message}`);
  }
}

/** What the first-run pages show and press, the same list the page tests and ui/e2e/first-run.spec.ts read. */
const WALK = JSON.parse(readFileSync(join(here, "..", "..", "..", "ui", "src", "lib", "welcome", "walk.json"), "utf8")).steps;
const control = (c) => inMain(c.role, c.name);
/** Controls on other pages the walk presses, and the closed details each sits behind. */
const TERMINAL_OPTIONS = JSON.parse(readFileSync(join(here, "..", "..", "..", "ui", "src", "lib", "welcome", "walk.json"), "utf8")).behindDetails.terminal;

/** The first-run flow, step by step, ending on the Workspaces page that Open Puddle leads to. */
async function firstRunToCreateForm() {
  for (const [i, step] of WALK.entries()) {
    await uia.waitFor(`the "${step.heading}" heading`, heading(step.heading), i === 0 ? 120_000 : undefined);
    if (step.start) {
      // The check waits for the person to press Start (Continue stays disabled until the run is done).
      await uia.click(step.start.name, control(step.start));
      // 6. Its report, copied to the Windows clipboard.
      await copyTheReport();
    }
    if (step.id === "interception") {
      const mode = await uia.waitFor("the recommended interception mode", { window: MAIN, role: "radio", nameRegex: "except sites known to break" });
      check("the recommended interception mode is preselected", mode.checked === true, JSON.stringify(mode));
    }
    if (step.id === "connect") {
      const code = await uia.waitFor("the bundled code-server choice", { window: MAIN, role: "radio", nameRegex: "Built-in VS Code server" });
      check("code-server is preselected on the Connect step", code.checked === true, JSON.stringify(code));
    }
    if (step.continue) await uia.click(`${step.continue.name} (from ${step.heading})`, control(step.continue));
  }
}

/**
 * Whether the program has unpacked the editor into its data folder: the folder's marker holds the
 * install's code-server.json (crates/puddle-host/src/boot.rs). The detail tells how far it is when it
 * is not.
 */
function editorUnpack() {
  const folder = join(dataDir, "guest-share", "puddle", "code-server");
  const marker = join(folder, ".puddle-installed");
  const manifest = readFileSync(join(installDir, "runtime", "code-server", "code-server.json"), "utf8");
  const done = existsSync(marker) && readFileSync(marker, "utf8") === manifest;
  const log = (() => {
    try {
      return readFileSync(join(dataDir, "logs", "puddle.log"), "utf8").split(/\r?\n/);
    } catch {
      return [];
    }
  })();
  const line = (text) => (log.findLast((l) => l.includes(text)) ?? "no such line in the log").slice(0, 200);
  const detail = done
    ? line("code-server installed for the guests")
    : `the folder is not complete (partial folder ${existsSync(`${folder}.partial`) ? "exists" : "absent"}); ${line("installing code-server for the guests")}`;
  return { done, detail };
}

/**
 * Company mode: the first pull through the proxy asks "sign in to the proxy <host> with your Windows
 * account?" (`GET /api/proxy-sign-in-questions`), the answer Allow is given as the inbox gives it
 * (`PUT /api/proxy-sign-in-questions/{host}`), and the download started again signs in and moves on.
 */
async function allowTheProxySignIn() {
  const host = new URL(companyInfo.interceptor.proxy_url).hostname.toLowerCase();
  await api("POST", "/api/image-download");
  const asked = await until(
    `the question to sign in to the proxy ${host}`,
    async () => ((await api("GET", "/api/proxy-sign-in-questions")).json?.waiting ?? []).includes(host),
    180_000,
    1000,
  ).catch(() => false);
  check(`the app asks before signing in to the proxy ${host} with the Windows account`, asked === true, JSON.stringify((await api("GET", "/api/proxy-sign-in-questions")).json));
  const allowed = await api("PUT", `/api/proxy-sign-in-questions/${encodeURIComponent(host)}`, { allow: true });
  const kept = allowed.json?.answers?.find((a) => a.host === host);
  check("Allow is kept for the proxy and the question goes", allowed.status === 200 && kept?.allow === true && !(allowed.json?.waiting ?? []).includes(host), `${allowed.status} ${allowed.body.slice(0, 300)}`);
  // A download that stopped on the question continues where it stopped.
  await api("POST", "/api/image-download");
  const moving = await until(
    "the image download to sign in and move on",
    async () => {
      const d = (await api("GET", "/api/image-download")).json;
      if (d?.state === "failed") throw new GiveUp(`the download failed: ${d.reason}`);
      return d?.state === "ready" || d?.state === "unpacking" || (d?.state === "downloading" && (d.bytes_done ?? 0) > 0) ? d : false;
    },
    300_000,
    2000,
  ).catch((err) => ({ error: String(err) }));
  check("the image download signs in to the proxy after Allow", !moving?.error, JSON.stringify(moving).slice(0, 300));
}

/** Fills the New workspace form as a person does and presses Create. */
async function createFromTheForm() {
  // The empty list shows the whole New workspace form under the page's heading.
  await uia.waitFor("the New workspace form", { window: MAIN, localized: "heading", name: "New workspace" });
  // The page is search first: the pasted address offers an "Add <address>" line, and choosing it makes
  // the repository's row. The checkbox is pressed through UI Automation, which needs no focus.
  await uia.fill("the search field", { window: MAIN, role: "edit", name: "Search or paste a URL" }, httpsUrl);
  await uia.click("the Add line of the address", { window: MAIN, role: "checkbox", nameRegex: "^Add " });
  await uia.waitFor("the repository's row", { window: MAIN, role: "edit", nameRegex: "^Directory of " });
  await uia.fill("the name", { window: MAIN, role: "edit", name: "Name" }, WORKSPACE);
  // Enter in the Name field submits the form. Real key presses go to the foreground window, so a key
  // that a passing window or the app's own redraw swallowed leaves the form as it was (the app then
  // logs no create at all). So the result is read from the list, and the Create button, which
  // UI Automation presses without any focus, is the fallback.
  await uia.type("the Name field", { window: MAIN, role: "edit", name: "Name" }, "", { enter: true });
  const listed = () => api("GET", "/api/workspaces").then((r) => r.json?.workspaces?.find((w) => w.name === WORKSPACE));
  const first = await until("the workspace to be listed after Enter", listed, 10_000, 500).catch(() => undefined);
  if (first) return first;
  note(`Enter did not make the workspace in 10 s; the window: ${JSON.stringify(mainWindow()).slice(0, 300)}; pressing Create instead`);
  await uia.click("Create workspace", inMain("button", "Create workspace"), 15_000).catch((err) => note(`the Create button was not pressable: ${err.message}`));
  return until("the workspace to be listed after pressing Create", listed, 60_000, 1000);
}

/**
 * Company mode: the traffic of the run went through the company proxy, by the app's own report and by
 * the proxy's own log (the report says what the app decided, the log what the proxy saw).
 */
async function checkTheCompanyProxyCarriedTheTraffic(branch) {
  const health = (await api("GET", "/api/network-health")).json;
  const port = String(companyInfo.interceptor.port);
  note(`network health: ${JSON.stringify({ proxy: health?.proxy, sign_in: health?.sign_in, pull_proxy: health?.pull_proxy })}`.slice(0, 1500));
  check("the app found the PAC file the machine is set to", health?.proxy?.pac_url === companyInfo.pac.url, `${health?.proxy?.pac_url} (wanted ${companyInfo.pac.url})`);
  const attempts = health?.sign_in?.attempts ?? [];
  check("the app signed in to the company proxy with the Windows sign-in", attempts.some((a) => a.result === "signed_in" && /ntlm|negotiate/i.test(a.scheme ?? "")), JSON.stringify(attempts).slice(0, 500));
  const roots = health?.roots?.certificates ?? [];
  check("the company root is among the roots Puddle copies into workspaces", roots.some((r) => /Puddle lab interceptor root/.test(r.subject ?? "")), `${roots.length} certificates`);
  const route = (health?.routes ?? []).find((r) => r.host === forge);
  check("the route chosen for the forge is the company proxy, from the PAC", route !== undefined && route.source === "pac" && route.hops.some((h) => h.includes(port)), JSON.stringify(route ?? health?.routes ?? []).slice(0, 500));
  check("image pulls go through the company proxy too", health?.pull_proxy?.via_upstream === true, JSON.stringify(health?.pull_proxy));

  const log = companyLog();
  const signIns = log.split(/\r?\n/).filter((l) => /NTLM leg3 .* accepted user=/.test(l));
  check("the company proxy's log holds the NTLM sign-in", signIns.length > 0, `${signIns.length} sign-ins`);
  const flows = log.split(/\r?\n/).filter((l) => l.includes("] FLOW ") && l.includes(`https://${forge}/`));
  check("the company proxy decrypted the clone's requests to the forge", flows.some((l) => /git-upload-pack/.test(l) && / 200$/.test(l)), flows.slice(0, 3).join(" | "));
  check("the company proxy decrypted the push to the forge", flows.some((l) => /git-receive-pack/.test(l) && / 200$/.test(l)), flows.filter((l) => /receive-pack/.test(l)).join(" | ") || `${branch}: no receive-pack line, ${flows.length} forge lines`);
  const archive = log.split(/\r?\n/).filter((l) => l.includes("] FLOW GET http://deb.debian.org/") && / 200$/.test(l));
  check("the company proxy carried the package archive's requests (plain HTTP, signed in)", archive.length > 0, `${archive.length} answered requests`);
}

// ---- the Windows shell around the window (desktop.ps1) ---------------------------------------------

const desktopScript = join(here, "desktop.ps1");
/** The Start menu shortcut's AppUserModelID, which the app's notifications carry. */
const appUserModelId = JSON.parse(readFileSync(join(here, "..", "tauri.conf.json"), "utf8")).identifier;
/** The main window's title: "Puddle", with the waiting count when the badge shows one (a page's name before it, in older builds); not the editor's. */
const MAIN_TITLE = `^(?!${WORKSPACE} - )(.+ - )?Puddle( \\(.+\\))?$`;

/** One desktop.ps1 action; its output, trimmed. */
function desktop(action, ...args) {
  const run = spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", desktopScript, action, ...args], { encoding: "utf8", timeout: 120_000 });
  if (run.status !== 0) throw new Error(`desktop.ps1 ${action} failed (${run.status}): ${(run.stderr || run.stdout || String(run.error)).slice(0, 400)}`);
  return run.stdout.trim();
}
/** The app's notifications in the Action Center, oldest first: [{ title, body }]. */
const toasts = () => [].concat(JSON.parse(desktop("toasts", appUserModelId) || "[]"));
/** The main window: `state`, or press `front`, `minimize` or `close`; returns { found, visible, minimized, foreground }. */
const mainWindow = (op = "state") => JSON.parse(desktop("window", String(app.pid), MAIN_TITLE, op));
/** Empties the app's notifications in the Action Center, so a phase counts only its own. */
const clearToasts = () => desktop("toasts-clear", appUserModelId);
/** The notifications in `now` that `before` did not have (the Action Center keeps a bounded, unordered list). */
function newSince(before, now) {
  const seen = before.map((t) => `${t.title}\n${t.body}`);
  return now.filter((t) => {
    const at = seen.indexOf(`${t.title}\n${t.body}`);
    if (at === -1) return true;
    seen.splice(at, 1);
    return false;
  });
}
const describeToasts = (list) => list.map((t) => `"${t.title}" / "${t.body}"`).join("; ") || "none";

/** A regular expression that matches `text` literally (JavaScript and .NET read it the same). */
const literally = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/**
 * The first run's System check: "Copy report" puts the report, as JSON, on the Windows clipboard.
 *
 * The page writes with `navigator.clipboard.writeText`, which the browser refuses while the page's document has no focus
 * (the Invoke of a UI Automation click does not give it one). One CI run saw the page say "The browser didn't let Puddle
 * copy" with the placeholder still on the clipboard: a refused write, not a late read. So each attempt puts the keyboard
 * focus on the button first, waits (bounded) for the clipboard to leave the placeholder, and a refusal is retried through
 * the same steps; every refusal is noted with the clipboard's owner and the window state, so a repeat names its cause.
 */
async function copyTheReport() {
  const name = "Copy report puts the system check's report, as JSON, on the Windows clipboard";
  const copy = WALK.find((step) => step.afterStart).afterStart;
  const attempts = 3;
  const refusals = [];
  /** One press of the button; the text on the clipboard when the page said it copied, else why not. */
  async function attempt(n) {
    const placeholder = `not the report ${Date.now()}-${n}`;
    desktop("clipboard-set", placeholder);
    mainWindow("front");
    await uia.call({ action: "focus", ...control(copy) }).catch(() => undefined);
    await uia.click(copy.name, control(copy), 120_000);
    const said = await uia
      .waitFor("what the page says about the copy", { window: MAIN, nameRegex: "^(Report copied\\.|The browser didn't let Puddle copy)" }, 20_000)
      .catch(() => undefined);
    const refused = said?.name?.startsWith("The browser didn't") ?? false;
    const read = () => JSON.parse(desktop("clipboard-get"));
    // A write the page reports as done reaches the clipboard within moments; a refusal leaves it alone, so it is read once.
    const text = refused ? read() : await until("the clipboard to change", () => (read() !== placeholder ? { now: read() } : false), 10_000, 250).then((r) => r.now, read);
    let report;
    try {
      report = JSON.parse(text);
    } catch {
      report = undefined;
    }
    const ok = report?.schema_version !== undefined && Array.isArray(report.checks) && report.checks.length > 0;
    const what = `the page said "${said?.name ?? "nothing"}"; the clipboard holds ${text === placeholder ? "what it held before" : JSON.stringify(text.slice(0, 160))}`;
    return { ok, what: `${what}; ${desktop("clipboard-owner")}; main window ${desktop("window", String(app.pid), MAIN_TITLE, "state")}` };
  }
  try {
    for (let n = 1; n <= attempts; n++) {
      const result = await attempt(n);
      if (result.ok) {
        for (const [i, why] of refusals.entries()) console.log(`note attempt ${i + 1} of the Copy report press failed first: ${why}`);
        check(name, true, `attempt ${n} of ${attempts}: ${result.what}`);
        return;
      }
      refusals.push(result.what);
    }
    check(name, false, refusals.map((why, i) => `attempt ${i + 1}: ${why}`).join(" | "));
  } catch (err) {
    check(name, false, `${err.message}${refusals.length ? ` | earlier: ${refusals.join(" | ")}` : ""}`);
  }
}

/** The names of the terminal's lines in the window (screen reader mode lists each line). */
async function terminalLines() {
  return (await uia.find({ window: MAIN, role: "listitem" }).catch(() => [])).map((e) => e.name);
}

/** The workspace's Terminal tab: a shell as the session user in the start folder, with sudo, and no error page. */
async function terminalTab(startFolder) {
  const whatShows = await step("the workspace's Terminal tab opens", async () => {
    mainWindow("front");
    await uia.click("the Workspaces link", { window: MAIN, role: "link", nameRegex: "^Workspaces" });
    await uia.click(`the ${WORKSPACE} workspace`, inMain("link", WORKSPACE));
    await uia.click("the Terminal tab", inMain("link", "Terminal"));
    return uia.waitFor("the Terminal page or an error page", { window: MAIN, localized: "heading", nameRegex: "^(Terminal|Something went wrong)$" }, 60_000);
  });
  // The route's code runs as the page renders: its New terminal button, or the error page instead.
  await uia.waitFor("the New terminal button or an error page", { window: MAIN, nameRegex: "^(New terminal|Something went wrong)$" }, 60_000).catch(() => undefined);
  const errorPage = await uia.find({ window: MAIN, localized: "heading", name: "Something went wrong" });
  const texts = errorPage.length > 0 ? (await uia.dump(MAIN).catch(() => [])).filter((l) => /\| /.test(l)).slice(0, 40).join(" ¦ ") : "";
  check("the Terminal tab shows the terminal, no error page", whatShows.name === "Terminal" && errorPage.length === 0, errorPage.length > 0 ? `the error page: ${texts}` : whatShows.name);
  if (errorPage.length > 0) {
    screenshot("terminal-error-page");
    check("the terminal reads agent, the start folder and sudo-ok", false, "no terminal: the tab shows an error page");
    return;
  }
  await step("a new terminal opens, its lines listed for a screen reader", async () => {
    // The switch sits in a closed details, which is not in the UI Automation tree: open its summary first.
    const modeSwitch = { window: MAIN, ...TERMINAL_OPTIONS.control };
    if ((await uia.find(modeSwitch)).length === 0) await uia.click(TERMINAL_OPTIONS.summary.name, { window: MAIN, ...TERMINAL_OPTIONS.summary });
    const mode = await uia.waitFor("the Screen reader mode switch", modeSwitch);
    if (mode.checked !== true) await uia.click("Screen reader mode", modeSwitch);
    await until("Screen reader mode to be on", async () => (await uia.find(modeSwitch))[0]?.checked === true, 10_000, 500);
    // The page opens a first terminal itself when there is none; New terminal only when it did not.
    const opened = await uia.waitFor("the first terminal tab", { window: MAIN, role: "tab", nameRegex: "^Terminal \\d+$" }, 15_000).catch(() => undefined);
    if (!opened) await uia.click("New terminal", inMain("button", "New terminal"));
    await uia.waitFor("the shell's prompt", { window: MAIN, role: "listitem", nameRegex: "[$#]\\s*$" }, 120_000);
  });
  const command = "whoami; pwd; sudo -n true && echo sudo-ok";
  await step("the command is typed into the terminal", async () => {
    // SendKeys goes to whatever holds the keyboard focus when it fires; msi run 50029483552 lost the whole
    // command (no echo, the prompt stayed empty). A line that shows no echo holds no keys, so typing it
    // again cannot double it.
    const echoed = async () => (await terminalLines()).some((l) => l.includes("whoami; pwd"));
    for (let attempt = 1; ; attempt++) {
      // The keys go to the window in front: make sure that is this one.
      if (!mainWindow("front").foreground) throw new Error("the main window did not come to the front");
      await uia.type("the terminal's input", { window: MAIN, role: "edit", nameRegex: `^Terminal \\d+, ${literally(WORKSPACE)}$` }, command, { enter: true });
      if (await until("the typed command to echo in the terminal", echoed, 15_000, 500).then(() => true, () => false)) return;
      if (attempt >= 3) throw new Error("the typed command never echoed in the terminal after 3 tries");
    }
  });
  const shows = (text) =>
    uia.waitFor(`the terminal line "${text}"`, { window: MAIN, role: "listitem", nameRegex: `^\\s*${literally(text)}\\s*$` }, 60_000).then(
      () => true,
      () => false,
    );
  const [user, folder, sudo] = [await shows("agent"), await shows(startFolder), await shows("sudo-ok")];
  screenshot("terminal");
  const lines = (await terminalLines()).filter((l) => l.trim()).slice(-12).join(" ¦ ");
  check("the terminal reads agent, the start folder and sudo-ok", user && folder && sudo, `whoami ${user}, pwd ${startFolder} ${folder}, sudo ${sudo}; lines: ${lines}`);
  await terminalRendering();
}

/**
 * The close button on a page that failed to load: the window's page is made to fail on purpose (every
 * request refused, then a reload shows the browser's error page), and the close button still hides the
 * window in the tray, the app keeps running, and the window comes back from a second start.
 */
async function closeOnABrokenPage() {
  mainWindow("front");
  const broken = await breakThePage(DEBUG_PORT);
  // The control: Puddle's own navigation is gone from the window, so the close below is pressed on a page
  // that is not Puddle's.
  const gone = await until("Puddle's navigation to be gone", async () => (await uia.find(inMain("link", "Workspaces"))).length === 0, 30_000, 1000).then(() => true, () => false);
  check("the main window's page failed to load on purpose (the control)", gone && broken.refused.length > 0, `refused: ${broken.refused.join(", ")}; navigation gone: ${gone}`);
  try {
    const hidden = [];
    for (const round of [1, 2]) {
      mainWindow("front");
      mainWindow("close");
      const s = await windowBecomes(`the window to hide on the broken page (close ${round})`, (w) => !w.visible).catch(() => mainWindow());
      hidden.push(!s.visible && !appExited);
      await reopen().catch(() => {});
    }
    check("the close button hides the window in the tray on a page that failed to load", hidden.every(Boolean), `hidden after each close: ${hidden.join(", ")}; exited: ${appExited}`);
  } finally {
    await broken.restore();
  }
}

/** Colours, font, size and a mouse selection of the terminal, read from the page over the policy's DevTools port. */
async function terminalRendering() {
  // Two SGR sequences by printf; the words appear in the output only (the typed command holds the escapes, not the words).
  const command = "printf '\\033[31mCOLOR-RED\\033[0m \\033[1;32mCOLOR-GREEN\\033[0m\\n'";
  await step("the colour sample is printed", async () => {
    await uia.type("the terminal's input", { window: MAIN, role: "edit", name: `Terminal 1, ${WORKSPACE}` }, command, { enter: true });
    await uia.waitFor("the colour sample line", { window: MAIN, role: "listitem", nameRegex: "COLOR-RED COLOR-GREEN" }, 60_000);
  });
  let report;
  try {
    report = await inspectTerminal(DEBUG_PORT);
  } catch (err) {
    check("the terminal's rendering could be read over DevTools", false, String(err?.message ?? err));
    return;
  }
  for (const c of report.checks) check(`terminal rendering: ${c.name}`, c.ok, c.detail);
  writeFileSync(join(out, "terminal-render.json"), JSON.stringify(report.dump, null, 2));
  if (report.checks.some((c) => !c.ok)) screenshot("terminal-rendering");
  let menu;
  try {
    menu = await inspectContextMenu(DEBUG_PORT);
  } catch (err) {
    check("the terminal's right-click menu could be driven over DevTools", false, String(err?.message ?? err));
    return;
  }
  for (const c of menu.checks) check(`terminal menu: ${c.name}`, c.ok, c.detail);
  writeFileSync(join(out, "terminal-menu.json"), JSON.stringify(menu.dump, null, 2));
  if (menu.checks.some((c) => !c.ok)) screenshot("terminal-menu");
}

/** The guest's clock, in seconds. */
async function guestNow(id) {
  const r = await guest(id, "date +%s.%N", { root: true, within: 60_000 });
  return Number.parseFloat(r.text.trim().split("\n").pop());
}

/** Waits until the main window is shown or hidden; its state. */
const windowBecomes = (what, wanted) => until(what, () => {
  const s = mainWindow();
  return s.found && wanted(s) ? s : false;
}, 30_000, 500);

/** A second start of the program, as from the Start menu: it brings the running app's window back. */
async function reopen() {
  spawnSync(appExe, [], { stdio: "ignore", timeout: 60_000 });
  return windowBecomes("the window to come back", (s) => s.visible && !s.minimized);
}

/**
 * A thread of its own that ticks every 100 ms and keeps the time of each tick, so a stall of the whole
 * runner (the main thread blocks in spawnSync and UI Automation calls, a thread of its own does not) can be
 * told from a stall of the guest alone. `stalls()` lists the pauses of 0.8 s or more as [start, end] seconds.
 */
function hostTicker() {
  const worker = new Worker(
    `const { parentPort } = require("node:worker_threads");
     const ticks = [];
     setInterval(() => ticks.push(Date.now() / 1000), 100);
     parentPort.on("message", () => parentPort.postMessage(ticks));`,
    { eval: true },
  );
  worker.unref();
  return {
    async stalls() {
      const ticks = await new Promise((resolve) => {
        worker.once("message", resolve);
        worker.postMessage("ticks");
      });
      await worker.terminate();
      return ticks.slice(1).map((t, i) => [ticks[i], t]).filter(([a, b]) => b - a >= 0.8);
    },
  };
}

/** The close button hides the window in the tray, tells so once, and the workspace runs on meanwhile. */
async function closeToTray(id) {
  const NOTICE = "Puddle is still running";
  clearToasts();
  const before = toasts();
  const beat = await guest(id, "rm -f /tmp/heartbeat; setsid sh -c 'while :; do date +%s.%N >> /tmp/heartbeat; sleep 0.5; done' </dev/null >/dev/null 2>&1 & echo $! > /tmp/heartbeat.pid; sleep 2; wc -l < /tmp/heartbeat", { root: true, within: 60_000 });
  note(`the guest's heartbeat started: ${beat.text.trim()} beats so far`);
  const from = await guestNow(id);
  const ticker = hostTicker();
  const events = [];
  const mark = (what) => events.push([Date.now() / 1000, what]);
  mainWindow("front");
  const hidden = [];
  for (const round of [1, 2]) {
    mark(`close ${round}`);
    mainWindow("close");
    const s = await windowBecomes(`the window to hide (close ${round})`, (w) => !w.visible).catch(() => mainWindow());
    hidden.push(!s.visible && !appExited);
    // Hidden long enough for a build to notice: half a minute the first time.
    await sleep(round === 1 ? 30_000 : 10_000);
    mark(`reopen ${round}`);
    await reopen().catch(() => {});
    mark(`reopened ${round}`);
  }
  const to = await guestNow(id);
  check("the close button hides the window in the tray and Puddle keeps running", hidden.every(Boolean), `hidden after each close: ${hidden.join(", ")}; exited: ${appExited}`);
  const told = newSince(before, toasts()).filter((t) => t.title === NOTICE);
  check("closing twice makes exactly one 'Puddle is still running' Windows notification", told.length === 1, `${told.length}: ${describeToasts(told)}`);
  const beats = (await guest(id, "kill $(cat /tmp/heartbeat.pid); cat /tmp/heartbeat", { root: true, within: 60_000 })).text
    .split("\n")
    .map(Number.parseFloat)
    .filter((t) => Number.isFinite(t) && t >= from - 1 && t <= to + 1);
  const marks = [from, ...beats, to].sort((a, b) => a - b);
  const gap = Math.max(...marks.slice(1).map((t, i) => t - marks[i]));
  const stalls = await ticker.stalls();
  const slow = marks.slice(1).map((t, i) => [marks[i], t]).filter(([a, b]) => b - a > 1);
  const at = (t) => `${(t - from).toFixed(1)}s`;
  note(
    `heartbeat gaps over 1 s (seconds after the start): ${slow.map(([a, b]) => `${at(a)}..${at(b)}`).join(", ") || "none"}; ` +
      `the runner's own stalls over 0.8 s (a thread of the test): ${stalls.map(([a, b]) => `${at(a)}..${at(b)}`).join(", ") || "none"}; ` +
      `window events: ${events.map(([t, what]) => `${what} ${at(t)}`).join(", ")}`,
  );
  // A gap the runner itself stalled through (the test's own thread stood still for 1.5 s or more across it,
  // as when the hosted machine is paused) is not the product's: the VM was not run, so nothing was left to beat.
  const unexplained = slow.filter(([a, b]) => b - a > 2 && !stalls.some(([x, y]) => y - x >= 1.5 && x <= b + 1 && y >= a - 1));
  check(
    "the guest's heartbeat has no gap over 2 s while the window is hidden (a stall of the whole runner aside)",
    Number.isFinite(from) && Number.isFinite(to) && beats.length > 0 && unexplained.length === 0,
    `${beats.length} beats over ${(to - from).toFixed(1)} s, longest gap ${gap.toFixed(2)} s`,
  );
}

/** A guest request to a host nobody allowed; waits until the inbox lists it. */
async function newRequest(id, host) {
  await guest(id, `curl -s -o /dev/null --max-time 20 https://${host}/ || git ls-remote https://${host}/ >/dev/null 2>&1 || true`, { within: 90_000 });
  return until(`the request for ${host} in the inbox`, async () => (await api("GET", "/api/pending")).json?.requests?.find((r) => r.host === host && r.state === "requested"), 60_000, 1000).catch(() => undefined);
}

/** A new request notifies only while the window is not in front, once, naming the workspace and the host. */
async function requestNotifications(id) {
  const front = mainWindow("front");
  clearToasts();
  const before = toasts();
  const inFront = await newRequest(id, "example.com");
  // Longer than the ten seconds a group of requests is held, so a late summary shows too.
  await sleep(15_000);
  const stillFront = mainWindow();
  const whileFront = newSince(before, toasts());
  check(
    "a new request makes no Windows notification while the window is in front",
    inFront !== undefined && front.foreground && stillFront.foreground && whileFront.length === 0,
    `request ${inFront ? "listed" : "not listed"}; in front before ${front.foreground}, after ${stillFront.foreground}; new: ${describeToasts(whileFront)}`,
  );
  const minimized = mainWindow("minimize");
  const middle = toasts();
  const away = await newRequest(id, "example.org");
  const first = await until("a notification for the request", () => newSince(middle, toasts()).length > 0, 30_000, 1000).catch(() => false);
  await sleep(15_000);
  const whileAway = newSince(middle, toasts());
  const names = whileAway.length === 1 && whileAway[0].title.startsWith(`${WORKSPACE} `) && /^example\.org:\d+ /.test(whileAway[0].body);
  check(
    "a new request while the window is minimized makes exactly one Windows notification, naming the workspace and the host",
    away !== undefined && minimized.minimized && first && whileAway.length === 1 && names,
    `request ${away ? "listed" : "not listed"}; minimized ${minimized.minimized}; new: ${describeToasts(whileAway)}`,
  );
  mainWindow("front");
}

/**
 * A create that takes 20 s or more tells that the workspace is ready, once, only while the window is not in front and
 * 'workspace ready' is on in Settings > Notifications. Three creates from the lab forge, each with the window and the
 * switch set one way and each removed again (the tray phase wants one workspace): the first two must make no
 * notification, the third exactly one titled "<name> is ready". The note on each create says how long it took; the
 * third is the control that shows the creates were slow enough. Clicking the toast is not tried: the Action Center
 * history lists a toast but offers no way to activate it.
 */
async function readyNotifications() {
  let took = 0;
  const make = async (name) => {
    // The create takes about 20 s by itself, so the forge is frozen for the first 25 s of it (the clone waits for it):
    // the notice needs a create of 20 s or more, and this makes every create one.
    const forgeProcesses = ["forgejo", "puddle-lab-forgejo"];
    note(`the forge is frozen: ${desktop("suspend", ...forgeProcesses)}`);
    const began = Date.now();
    const creating = api("POST", "/api/workspaces", { name, repositories: [{ url: httpsUrl }] });
    await sleep(25_000);
    note(`the forge runs again: ${desktop("resume", ...forgeProcesses)}`);
    const made = await creating;
    const id = made.json?.id;
    if (!id) throw new Error(`the create of ${name} answered ${made.status} ${made.body.slice(0, 200)}`);
    let started = false;
    await until(`${name} to run`, async () => {
      const w = (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.id === id);
      if (!w) throw new GiveUp("the workspace vanished");
      if (["crashed", "volume_missing"].includes(w.status)) throw new GiveUp(`the workspace is ${w.status}`);
      if (w.status === "running" && !w.busy) return w;
      if (!started && !w.busy && ["created", "stopped"].includes(w.status)) {
        started = true;
        await api("POST", `/api/workspaces/${id}/start`);
      }
      return false;
    }, 900_000, 2000);
    took = Math.round((Date.now() - began) / 1000);
    note(`${name} took ${took} s from the create to running`);
    // Longer than the notifier's own delay before it shows a notice.
    await sleep(10_000);
    return id;
  };
  const drop = async (id) => {
    await api("POST", `/api/workspaces/${id}/stop`);
    await until("the extra workspace to be stopped", async () => (await api("GET", "/api/workspaces")).json?.workspaces?.find((w) => w.id === id)?.status === "stopped", 180_000, 2000).catch(() => {});
    const seen = await api("GET", `/api/workspaces/${id}/delete-check`);
    await api("DELETE", `/api/workspaces/${id}`, { confirm: true, fingerprint: seen.json?.fingerprint });
    await until("the extra workspace to be gone", async () => !(await api("GET", "/api/workspaces")).json?.workspaces?.some((w) => w.id === id), 180_000, 2000).catch(() => {});
  };
  const round = async (name, { front, on }) => {
    await saveGlobalSettings({ ui: { notify_workspace_ready: on } });
    mainWindow(front ? "front" : "minimize");
    clearToasts();
    const before = toasts();
    const id = await make(name);
    const told = newSince(before, toasts()).filter((t) => t.title.startsWith(`${name} `));
    const state = mainWindow();
    await drop(id);
    return { told, state, took };
  };
  try {
    const off = await round("ready-switch-off", { front: false, on: false });
    check("with 'workspace ready' off, a create while the window is minimized makes no notification", off.state.minimized && off.told.length === 0, `minimized ${off.state.minimized}; new: ${describeToasts(off.told)}`);
    const front = await round("ready-in-front", { front: true, on: true });
    check("a create while the window is in front makes no 'ready' notification", front.state.foreground && front.told.length === 0, `in front ${front.state.foreground}; new: ${describeToasts(front.told)}`);
    const away = await round("ready-minimized", { front: false, on: true });
    check(
      "a create while the window is minimized makes exactly one notification, naming the workspace as ready",
      away.state.minimized && away.told.length === 1 && away.told[0].title === "ready-minimized is ready",
      `minimized ${away.state.minimized}; the create took ${away.took} s (the notice needs 20); new: ${describeToasts(away.told)}`,
    );
  } finally {
    await saveGlobalSettings({ ui: { notify_workspace_ready: true } });
    mainWindow("front");
  }
}

/** Activity's "Export" saves the records as a .jsonl file in Downloads. */
async function exportActivity() {
  const downloads = join(homedir(), "Downloads");
  const earlier = new Set(existsSync(downloads) ? readdirSync(downloads) : []);
  const saved = await step("Activity's Export JSON lines is pressed", async () => {
    mainWindow("front");
    await uia.click("the Activity link", { window: MAIN, role: "link", nameRegex: "^Activity" });
    await uia.waitFor("the Activity heading", heading("Activity"));
    await uia.call({ action: "focus", ...inMain("button", "Export") });
    await uia.click("Export", inMain("button", "Export"));
    return uia.waitFor("the page's word on the export", { window: MAIN, nameRegex: "^(Saved [\\d,.\\s]+ records? as puddle-activity-.+\\.jsonl\\.|Nothing to export|Export cancelled)" }, 120_000);
  }).catch((err) => ({ name: `nothing: ${err.message}` }));
  const said = /^Saved ([\d,.\s]+) records? as (puddle-activity-.+\.jsonl)\.$/.exec(saved.name ?? "");
  const file = await until(
    "the export in Downloads",
    () => readdirSync(downloads).find((f) => !earlier.has(f) && /^puddle-activity-.*\.jsonl$/.test(f)),
    60_000,
    1000,
  ).catch(() => undefined);
  const lines = file ? readFileSync(join(downloads, file), "utf8").split("\n").filter((l) => l.trim()) : [];
  const valid = lines.every((l) => {
    try {
      const record = JSON.parse(l);
      return record !== null && typeof record === "object" && !Array.isArray(record);
    } catch {
      return false;
    }
  });
  const count = said ? Number(said[1].replace(/\D/g, "")) : undefined;
  check(
    "Export saves the records in Downloads, one JSON object a line, as many as the page says",
    file !== undefined && lines.length > 0 && valid && said?.[2] === file && count === lines.length,
    `page: "${saved.name}"; file: ${file ?? "none"} with ${lines.length} lines, all JSON ${valid}; new in Downloads: ${readdirSync(downloads).filter((f) => !earlier.has(f)).join(", ") || "nothing"}`,
  );
  check("the export holds no token", lines.length > 0 && !lines.some((l) => l.includes(info.token)), `${lines.length} lines`);
}

/** The tray's "Quit Puddle" with the workspace running ends every process of Puddle, and the next start lists the workspace as stopped. */
async function quitFromTheTray(id) {
  const started = Date.now();
  // The reported failure: Quit did nothing while Windows' localhost certificate Security Warning was
  // still open. Stop answering it, make the app ask again, and quit with the dialog left unanswered.
  clearInterval(certificate);
  spawnSync("certutil", ["-user", "-delstore", "Root", "localhost"], { stdio: "ignore" });
  api("POST", "/api/dev-certificate/trust").catch(() => {});
  const dialog = await until(
    "the certificate Security Warning to open",
    async () => ((await uia.call({ action: "find", window: "^Security Warning$" })).items?.length > 0 ? true : false),
    20_000,
    1000,
  ).catch(() => false);
  note(`the Security Warning was ${dialog ? "open" : "not shown (the certificate was already trusted)"} when Quit was chosen`);
  const chosen = desktop("tray-quit");
  const left = await until(
    "no Puddle process left",
    () => {
      const now = JSON.parse(desktop("processes", "puddle-app", "puddle", "msb"));
      return now.length === 0 ? [] : false;
    },
    90_000,
    2000,
  ).catch(() => JSON.parse(desktop("processes", "puddle-app", "puddle", "msb")));
  check(
    "the tray's Quit Puddle with the workspace running leaves no puddle-app.exe, puddle.exe or msb.exe process within 90 s",
    chosen === "quit chosen" && left.length === 0,
    `${chosen}; after ${Math.round((Date.now() - started) / 1000)} s: ${left.map((p) => `${p.name} ${p.id}`).join(", ") || "none"}`,
  );
  // Whatever is left would hold the data folder: end it before the next start.
  for (const p of left) spawnSync("taskkill", ["/PID", String(p.id), "/T", "/F"], { stdio: "ignore" });
  uia?.close();
  uia = undefined;
  launchApp();
  await connectToApp();
  const w = (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.id === id);
  check("a new start lists the workspace as stopped", w?.status === "stopped", JSON.stringify(w ?? null).slice(0, 300));
}

/**
 * The tray's workspace entries on the real workspace: Stop, then Start, then Open editor from the workspace's
 * submenu (desktop.ps1 tray-entry, a real right click; the keyboard chooses when Automation lists no popup
 * entries). The workspace is the only one listed, so it is the first of one. Each entry's effect is read from the
 * API (the status) or the window list (an editor window), never from the menu itself. The workspace runs again at
 * the end, as the next phase wants it.
 */
async function trayWorkspaceEntries(id) {
  const status = async () => (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.id === id);
  const choose = (title, entry, index) => {
    try {
      return desktop("tray-entry", title, entry, "1", "0", String(index));
    } catch (err) {
      return String(err.message);
    }
  };
  const chosen = (out) => out.startsWith("entry chosen");
  // The menu follows a status change within a moment (an event, and a re-read every 10 s).
  const settle = () => sleep(5000);

  await idle(id);
  await settle();
  const stopAsked = choose(`${WORKSPACE} - running`, "Stop", 2);
  const stopped = await until("the workspace to stop after the tray's Stop", async () => {
    const w = await status();
    return w?.status === "stopped" && !w.busy ? w : false;
  }, 180_000, 2000).catch(async () => await status());
  check("the tray's Stop on the running workspace stops it", chosen(stopAsked) && stopped?.status === "stopped", `${stopAsked}; status ${stopped?.status}, busy ${stopped?.busy}`);
  if (stopped?.status !== "stopped") return;

  await settle();
  const startAsked = choose(`${WORKSPACE} - stopped`, "Start", 1);
  const running = await until("the workspace to run after the tray's Start", async () => {
    const w = await status();
    return w?.status === "running" && !w.busy ? w : false;
  }, 300_000, 2000).catch(async () => await status());
  check("the tray's Start on the stopped workspace starts it", chosen(startAsked) && running?.status === "running", `${startAsked}; status ${running?.status}, busy ${running?.busy}`);
  if (running?.status !== "running") return;

  await settle();
  const editors = () => appWindows().filter((t) => t.startsWith(`${WORKSPACE} - `)).length;
  const before = editors();
  const editorAsked = choose(`${WORKSPACE} - running`, "Open editor", 0);
  const more = await until("an editor window after the tray's Open editor", () => (editors() > before ? editors() : false), 120_000, 1500).catch(() => editors());
  check("the tray's Open editor opens an editor window for the workspace", chosen(editorAsked) && more > before, `${editorAsked}; editor windows ${before} before, ${more} after; windows: ${appWindows().join(" | ")}`);
  screenshot("tray-editor");
}

/**
 * A tray entry that fails shows a notification. The menu follows each status change within milliseconds (an event
 * re-lists it, and the open popup loses the entry), so an entry the service refuses can only be met while the
 * workspace is busy in a way the menu learns of at its 10 s re-read alone: a reclaim of a stopped workspace's disk
 * (busy "reclaiming" for the seconds its maintenance VM runs; the status stays "stopped", so no status event). The
 * menu is opened on the stopped workspace's Start and held open (desktop.ps1 tray-entry with a hold prefix), the
 * reclaim is asked through the API, and the held Start is chosen at once: the service refuses with "busy
 * (reclaiming)", and the tray must say so in one notification. A re-read that falls between the reclaim and the
 * choice re-lists the menu first (the app's log says when) and leaves no Start to choose; only then is the round
 * tried once more. The workspace runs again at the end, as the next phase wants it.
 */
async function trayEntryThatFails(id) {
  const status = async () => (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.id === id);
  const settled = (want) => async () => {
    const w = await status();
    return w?.status === want && !w.busy ? w : false;
  };
  await idle(id);
  await api("POST", `/api/workspaces/${id}/stop`);
  const stopped = await until("the workspace to be stopped", settled("stopped"), 180_000, 2000).catch(async () => await status());
  check("the workspace is stopped through the API before the tray menu opens", stopped?.status === "stopped", `status ${stopped?.status}, busy ${stopped?.busy}`);
  if (stopped?.status !== "stopped") return;

  let round = await startDuringAReclaim(id);
  if (round.relisted.length > 0) {
    note(`the tray menu was re-listed between the reclaim and the choice (at ${round.relisted.join(", ")}): its 10 s re-read; once more`);
    round = await startDuringAReclaim(id);
  }
  const { said, reclaim, before, from, relisted } = round;
  check("a reclaim of the stopped workspace is asked through the API while the tray menu is open", reclaim?.status === 202, `${reclaim?.status} ${reclaim?.body.slice(0, 200)}`);
  check("the held Start entry is chosen before the tray menu learns of the reclaim", said.includes("entry chosen") && relisted.length === 0, `re-listed: ${relisted.join(", ") || "no"}; ${said.slice(0, 600)}`);

  const failed = await until("a notification for the refused Start", () => newSince(before, toasts()).filter((t) => t.title.startsWith("Could not")).length > 0, 60_000, 1500).catch(() => false);
  await sleep(5000);
  const all = toasts();
  const told = newSince(before, all).filter((t) => t.title.startsWith("Could not"));
  check("a tray entry that fails makes exactly one notification", failed && told.length === 1, `${told.length}: ${describeToasts(newSince(before, all))}`);
  check("it names the workspace and the action", told[0]?.title === `Could not start ${WORKSPACE}`, told[0]?.title);
  check("it says the workspace is busy", /is busy \(reclaiming\)/.test(told[0]?.body ?? ""), told[0]?.body);
  if (told.length !== 1) {
    note(`desktop.ps1 said: ${said}`);
    note(`the Action Center holds: ${describeToasts(all)}`);
    const lines = appLog.slice(from).split("\n").filter((l) => /puddle_app::(tray|tray_workspaces|notify)|reclaim/.test(l));
    note(`the app's tray, notify and reclaim lines since the menu opened:\n${lines.join("\n") || "none"}`);
  }

  await until("the reclaim to end", settled("stopped"), 180_000, 2000).catch(() => {});
  await api("POST", `/api/workspaces/${id}/start`);
  const running = await until("the workspace to run again", settled("running"), 300_000, 2000).catch(async () => await status());
  check("the workspace runs again after the refused Start", running?.status === "running", `status ${running?.status}, busy ${running?.busy}`);
}

/**
 * One round of trayEntryThatFails: the menu held open on the stopped workspace's Start, a reclaim asked, the held
 * Start chosen. `relisted` holds the times the app's log says the tray menu was re-listed between the reclaim and
 * the choice (none when the menu still offered Start).
 */
async function startDuringAReclaim(id) {
  await idle(id);
  // The menu follows the stop within a moment; the wait lets it settle on "stopped".
  await sleep(5000);
  clearToasts();
  const before = toasts();
  const from = appLog.length;
  const hold = join(tmpdir(), `puddle-tray-hold-${Date.now()}`);
  const child = spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", desktopScript, "tray-entry", `${WORKSPACE} - stopped`, "Start", "1", "0", "1", hold], { stdio: ["ignore", "pipe", "pipe"] });
  let said = "";
  child.stdout.on("data", (d) => (said += d));
  child.stderr.on("data", (d) => (said += d));
  const ended = new Promise((resolve) => child.on("close", resolve));
  const open = await until("the tray menu to be open on the workspace's Start", () => existsSync(`${hold}.open`), 90_000, 200).catch(() => false);
  if (!open) {
    child.kill();
    await ended;
    return { said, reclaim: undefined, before, from, relisted: [] };
  }
  const asked = Date.now();
  const reclaim = await api("POST", `/api/workspaces/${id}/reclaim`);
  writeFileSync(`${hold}.go`, "go");
  await ended;
  const chosen = Date.now();
  // The app's log lines arrive through a pipe: give the ones written before the choice a moment to come in.
  await sleep(1000);
  const relisted = [...appLog.slice(from).matchAll(/^(\S+Z)\s+INFO puddle_app::tray: the tray menu lists workspaces/gm)]
    .map((m) => m[1])
    .filter((at) => Date.parse(at) >= asked && Date.parse(at) <= chosen);
  return { said, reclaim, before, from, relisted };
}

// ---- the run ---------------------------------------------------------------------------------------

try {
  await connectToApp();
  check("the installed app starts and answers its API", true, conn.url);
  uia = await Uia.start(app.pid);
  // Windows asks once to trust the app's own localhost certificate (the editor's origin), whenever the
  // app first needs it; the user answers Yes, so a poll does, for the whole run.
  certificate = setInterval(() => {
    uia?.call({ action: "click", window: "^Security Warning$", role: "pane", name: "Yes" }).then((r) => {
      if (r.found) note("the Windows certificate dialog for localhost: answered Yes");
    }, () => {});
  }, 2000);
  certificate.unref();

  // What the settings screen and the identity forms do through the same API; the forge is on this
  // computer, so a workspace may reach this computer's own addresses (the Loopback switch).
  const toggled = await saveGlobalSettings({ workspace_defaults: { local_toggles: { loopback: true } } });
  check("the 'this computer' switch is on for new workspaces", toggled.status === 200, `${toggled.status} ${toggled.body.slice(0, 200)}`);
  const stored = await api("POST", "/api/credentials/stored", { host: forge, token: info.token });
  check("the access token is pasted and kept, never echoed", stored.status === 201 && !stored.body.includes(info.token), `${stored.status}`);
  const identity = await api("POST", "/api/identities", {
    label: "Lab",
    author: { name: "Usable Run", email: "usable@example.org" },
    credentials: [{ host: forge, source: stored.json.source, covers: { owners: [info.owner], rest_of_host: false } }],
  });
  check("an identity covers the forge's account", identity.status === 201, `${identity.status} ${identity.body.slice(0, 200)}`);

  // 1. An SSH remote of a host Puddle does not end SSH for is refused with the explicit message (use the HTTPS URL), and nothing is made.
  const ssh = await api("POST", "/api/workspaces", { name: "ssh-refused", repositories: [{ url: sshUrl }] });
  check("an SSH remote is refused with the explicit message", ssh.status >= 400 && ssh.status < 500 && /for another host, use the repository.s HTTPS U/.test(ssh.body), `${ssh.status} ${ssh.body.slice(0, 200)}`);
  const none = await api("GET", "/api/workspaces");
  check("the refused create made no workspace", none.json?.workspaces?.length === 0, none.body.slice(0, 200));

  // The browser a link opens against Puddle's Quit: first, before the create form, so a flaky create
  // cannot hide it (the direct run only: no workspace is needed).
  if (!company) {
    await browserSurvivesQuit({ desktop, check, note, conn: () => conn, debugPort: DEBUG_PORT }).catch((err) => check("the browser after a Quit ran to the end", false, String(err?.message ?? err)));
    // The phase left the app quit: start it again, with its window driver.
    uia?.close();
    launchApp();
    await connectToApp();
    uia = await Uia.start(app.pid);
  }

  // Company mode: the PAC's proxy is not named in the settings alone (Windows' automatic detection is
  // on as well) and is outside the machine's DNS suffix, so Puddle asks before it signs in to it with
  // the Windows account, and the image pull waits for that answer. Start the pull, see the question,
  // answer Allow the way the inbox does, and the pull goes on with the sign-in.
  if (company) await step("the proxy sign-in question is asked and Allow lets the image pull sign in", allowTheProxySignIn);

  // 2. The real create, through the window: the first-run steps, then the New workspace form.
  const walkStarted = Date.now();
  await step("the first-run steps lead to the first workspace's form", firstRunToCreateForm);
  // The program unpacks the editor from its start, while the first-run steps are on screen, so the
  // first create has nothing left to wait for.
  const atTheEnd = editorUnpack();
  // A runner with the scanner off needs about as long for the unpack as for the steps, so the end
  // of the steps may come a few seconds before the folder is complete: it must not be longer.
  const editor = atTheEnd.done
    ? atTheEnd
    : await until("the editor's folder to be complete", () => { const e = editorUnpack(); return e.done && e; }, 30_000, 500).catch(() => editorUnpack());
  check(
    "the editor is unpacked by the first create (it starts with the program, behind the first-run steps)",
    editor.done,
    `${editor.detail}; the first-run steps took ${Math.round((Date.now() - walkStarted) / 1000)} s; complete at their end: ${atTheEnd.done}`,
  );
  const created = await step("the New workspace form is filled and sent", createFromTheForm);
  const id = created.id;
  note(`workspace ${WORKSPACE} has the id ${id}`);
  let started = false;
  const running = await until(
    `workspace ${id} to run (the create clones the private repository, then the image is pulled and the machine boots)`,
    async () => {
      const w = (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.id === id);
      if (!w) throw new GiveUp("the workspace vanished");
      if (["crashed", "volume_missing"].includes(w.status)) throw new GiveUp(`the workspace is ${w.status}`);
      if (w.status === "running" && !w.busy) return w;
      if (!started && !w.busy && ["created", "stopped"].includes(w.status)) {
        started = true;
        await api("POST", `/api/workspaces/${id}/start`);
      }
      return false;
    },
    900_000,
    2000,
  );
  check("a workspace made from the lab forge's private repository is running", running.status === "running", `${running.status}, image ${running.image}`);
  // The create allowed the forge itself before the first clone, so nobody approves it and nobody
  // clones again: the checkout is there and the rule says who made it.
  const checkout = `${REPO_FOLDER}/package.json`;
  const rules = (await api("GET", "/api/rules")).json?.rules ?? [];
  const grant = rules.find((r) => r.pattern === forge && r.effect === "allow" && r.scope?.type === "workspace" && r.scope.workspace === id);
  check("the create made an allow rule for the forge, marked as made by the create", grant?.created_by === "workspace_create", JSON.stringify(grant ?? rules));
  const cloned = (await guest(id, `test -f ${checkout} && echo present`, { root: true, within: 60_000 })).text.includes("present");
  check("the private repository is cloned into the workspace with the injected credential", cloned, checkout);
  const settled = await idle(id).catch(() => undefined);
  check("the workspace is idle and running after the clone", settled?.status === "running", JSON.stringify(settled));

  // 3. The browser editor opens in its own window, from the Connect step of the workspace list.
  await step("the Connect step opens the browser editor", async () => {
    await uia.click("the Workspaces link", { window: MAIN, role: "link", nameRegex: "^Workspaces" });
    await uia.click(`Connect to ${WORKSPACE}`, inMain("button", `Connect to ${WORKSPACE}`));
    await uia.waitFor("the Connect step", { window: MAIN, localized: "dialog", name: `Connect to ${WORKSPACE}` });
    await uia.click("Open isolated VS Code", inMain("button", "Open isolated VS Code"));
  });
  const title = await until(
    "the editor window, titled with the workspace",
    () => {
      return appWindows().find((t) => t.startsWith(`${WORKSPACE} - `));
    },
    120_000,
    1500,
  ).catch(() => undefined);
  check("the editor opens in its own window", title !== undefined, `windows: ${appWindows().join(" | ")}`);
  // What the window shows: the workbench's Explorer rooted at the checkout (one repository, no start folder), listing its package.json.
  await step("the editor window shows the Explorer rooted at the checkout", async () => {
    await uia.waitFor("the Files Explorer tree", { window: EDITOR, role: "tree", name: "Files Explorer" }, 180_000);
    await uia.waitFor("the checkout's package.json in the Explorer root", { window: EDITOR, role: "treeitem", name: "package.json" }, 60_000);
  }).catch((err) => {
    check("the editor window shows the Explorer rooted at the checkout", false, err.message);
  });
  const server = await until(
    "the editor server in the guest",
    async () => {
      const r = await guest(id, "pgrep -af code-server | head -2", { root: true, within: 60_000 });
      return r.text.includes("code-server") ? r.text : false;
    },
    240_000,
    3000,
  ).catch(() => undefined);
  check("the editor's server runs in the guest", server !== undefined, (server ?? "").slice(0, 200));
  screenshot("editor");

  // 4. A real build. Node and npm come from the distribution's own archive (an apt mirror the user approves).
  const aptDone = await runApproving(
    "apt",
    id,
    "export DEBIAN_FRONTEND=noninteractive; apt-get update -qq >/tmp/apt.log 2>&1 && apt-get install -y -qq --no-install-recommends nodejs npm >>/tmp/apt.log 2>&1; echo apt=$?; tail -3 /tmp/apt.log",
    { root: true, within: 900_000, ok: (r) => /apt=0/.test(r.text) },
  );
  check("nodejs and npm install from the distribution's archive after the approvals", /apt=0/.test(aptDone.text), `after ${aptDone.attempts} tries: ${aptDone.text.slice(-300)}`);
  const rootDir = (await guest(id, "find /workspace -maxdepth 2 -name package.json -not -path '*/node_modules/*' | head -1 | xargs dirname")).text.trim().split("\n").pop();
  check("the checkout is in the workspace", rootDir.startsWith("/workspace/"), rootDir);
  const build = await guest(id, `cd ${rootDir} && node --version && npm --version && npm install --no-audit --no-fund 2>&1 | tail -2 && npm run build 2>&1 && npm test 2>&1 | tail -8 && node dist/app.js`);
  check("npm run build and npm test pass in the workspace", build.code === 0 && /build ok/.test(build.text) && /hello from usable/.test(build.text), build.text.slice(-500));

  // 5. Push with the injected credential.
  const branch = `usable-${Date.now()}`;
  const push = await guest(
    id,
    `set -eu; cd ${rootDir}; git checkout -q -b ${branch}; git add -f dist/build-stamp.txt; git commit -q -m "build from the usable run"; git push -q origin ${branch} 2>&1; git log -1 --format=%ae; git rev-parse HEAD`,
  );
  const lines = push.text.trim().split("\n");
  const [author, head] = [lines.at(-2), lines.at(-1)];
  check("git push from the workspace succeeds", push.code === 0 && /^[0-9a-f]{40}$/.test(head ?? ""), push.text.slice(-400));
  check("the commit carries the identity's author", author === "usable@example.org", author);
  const asked = spawnSync(
    "curl.exe",
    ["--silent", "--show-error", "--ssl-no-revoke", "--cacert", info.root_pem, "--resolve", `${forge}:${info.port}:127.0.0.1`, "-H", `Authorization: token ${info.token}`, `https://${forge}:${info.port}/api/v1/repos/${info.owner}/${info.repo}/branches/${branch}`],
    { encoding: "utf8" },
  );
  let forgeHead;
  try {
    forgeHead = JSON.parse(asked.stdout).commit?.id;
  } catch {
    forgeHead = undefined;
  }
  check("the push reached the forge at the same commit", forgeHead === head, `${forgeHead}${forgeHead === head ? "" : ` curl: ${asked.stderr.slice(0, 200)} ${asked.stdout.slice(0, 200)} forge log: ${forgeLog()}`}`);

  // The token is nowhere a guest, the API or the audit log could show it. The control comes first: a
  // token planted in a file and in a process's environment must be found, or the search proves nothing.
  const [first, second] = [info.token.slice(0, 20), info.token.slice(20)];
  const search =
    `w="${first}""${second}"; printf '%s\\n' "$w" "$(printf 'x-access-token:%s' "$w" | base64 -w0)" "$(printf '%s' "$w" | base64 -w0)" > /dev/shm/.p; ` +
    `echo procs=$(cat /proc/[0-9]*/environ /proc/[0-9]*/cmdline 2>/dev/null | tr '\\0' '\\n' | grep -cFf /dev/shm/.p); ` +
    `echo files=$(grep -rlaFf /dev/shm/.p --exclude-dir=proc --exclude-dir=sys --exclude-dir=dev --exclude=.p / 2>/dev/null | grep -v '^/dev/shm/.p$' | tr '\\n' ' '); rm -f /dev/shm/.p; echo done`;
  const planted = await guest(id, `w="${first}""${second}"; printf '%s\\n' "$w" > /root/planted.txt; env PLANTED="$w" sleep 120 & pid=$!; sleep 1; ${search}; kill $pid; rm -f /root/planted.txt`, { root: true });
  check("the token search finds a planted token (the control)", !/procs=0/.test(planted.text) && planted.text.includes("/root/planted.txt"), planted.text.replace(info.token, "<token>").slice(-300));
  const found = await guest(id, search, { root: true });
  check("the guest holds no token in a process or a file", /procs=0/.test(found.text) && /files=\s*\n?done/.test(found.text), found.text.slice(-300));
  const audit = await api("GET", `/api/audit?workspace=${id}&type=connection&limit=200`);
  check("the audit log holds no token and says the connections were injected", audit.status === 200 && !audit.body.includes(info.token) && audit.body.includes('"injected":true'), `${audit.status}`);
  const listing = await api("GET", "/api/identities");
  check("the API never gives the token back", !listing.body.includes(info.token) && !stored.body.includes(info.token));
  check("the app's log holds no token", !appLog.includes(info.token));
  check("requests were approved in the inbox", approved.length > 0, approved.join("; "));

  if (company) await checkTheCompanyProxyCarriedTheTraffic(branch);

  // 7 to 11. The app's shell around its window, with the workspace running. The direct run only: the
  // company run is about the network, and the shell does not change behind a proxy.
  if (!company) {
    const listed = (await api("GET", "/api/workspaces")).json?.workspaces?.find((w) => w.id === id);
    const phase = (what, run) => run().catch((err) => check(`${what} ran to the end`, false, String(err?.message ?? err)));
    await phase("the Terminal tab", () => terminalTab(listed?.start_folder ?? REPO_FOLDER));
    await phase("the close button", () => closeToTray(id));
    await phase("the request notifications", () => requestNotifications(id));
    await phase("the ready notifications", readyNotifications);
    await phase("the Activity export", exportActivity);
    await phase("the close button on a broken page", closeOnABrokenPage);
    await phase("the tray's workspace entries", () => trayWorkspaceEntries(id));
    await phase("the tray entry that fails", () => trayEntryThatFails(id));
    await phase("the restart after a restore", () =>
      restartAfterRestore({
        id,
        oldPid: app.pid,
        api,
        conn: () => conn,
        desktop,
        mainTitle: MAIN_TITLE,
        check,
        note,
        adopt: async (pid) => {
          // The successor was not started by this script: it becomes the run's app, with its own window and API.
          uia?.close();
          uia = undefined;
          app = { pid };
          appExited = false;
          await connectToApp();
          uia = await Uia.start(pid);
        },
      }),
    );
    await phase("the tray's Quit", () => quitFromTheTray(id));
  }

  // Stop and delete, as the user does at the end.
  await api("POST", `/api/workspaces/${id}/stop`);
  await until("the workspace to be stopped", async () => (await api("GET", "/api/workspaces")).json?.workspaces?.find((w) => w.id === id)?.status === "stopped", 180_000, 2000).catch(() => {});
  const seen = await api("GET", `/api/workspaces/${id}/delete-check`);
  const gone = await api("DELETE", `/api/workspaces/${id}`, { confirm: true, fingerprint: seen.json?.fingerprint });
  check("the workspace is deleted", [200, 202, 204].includes(gone.status), `${gone.status} ${gone.body.slice(0, 200)}`);
  await until("the workspace to be gone", async () => !(await api("GET", "/api/workspaces")).json?.workspaces?.some((w) => w.id === id), 180_000, 2000).catch((err) => check("the workspace goes away", false, String(err)));
} catch (err) {
  check("the usable run ran to the end", false, String(err?.stack ?? err));
  note(`windows at the end: ${appWindows().join(" | ") || "none"}`);
  screenshot("failure");
} finally {
  debugPortPolicy(undefined);
  writeFileSync(join(out, "app.log"), appLog);
  if (info) writeFileSync(join(out, "forgejo-server.log"), forgeLog());
  if (companyInfo) writeFileSync(join(out, "company-proxy.log"), companyLog());
  if (companyLab) writeFileSync(join(out, "company-lab.out"), companyLabLog);
  uia?.close();
  stopCompanyNetwork();
  stopForge();
  if (!appExited) spawnSync("taskkill", ["/PID", String(app.pid), "/T", "/F"], { stdio: "ignore" });
}

if (failures.length > 0) {
  console.error(`\n${failures.length} check(s) failed: ${failures.join("; ")}`);
  process.exit(1);
}
console.log("\nthe usable run passed");
process.exit(0);
