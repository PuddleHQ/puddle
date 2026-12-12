// SPDX-License-Identifier: AGPL-3.0-or-later
// The usable run's "browser survives a quit" phase: a link the app hands to the default browser must not
// close that browser when Puddle quits.
//
// Why it needs the real app: Windows puts Puddle in a kill-on-close job, and every process Puddle starts
// without breakaway sits in it. A link goes through the opener plugin (shell.rs `opener`, ShellExecute),
// which may start the browser as a child of Puddle when no browser runs yet. Only a real install on a
// real Windows shows whether the user's browser window and tabs then die with Puddle.
//
// Steps: record the default browser; end every msedge.exe (the runner's default browser) so none runs;
// open `https://example.com/` from the main window the way a clicked `target="_blank"` link does (a
// window.open over the DevTools port, as a user gesture), which the shell hands to the opener; wait for a
// msedge.exe browser process (one with no `--type=`) and record its parent; choose the tray's Quit; wait
// for every Puddle process to end, then 5 s; the browser process must still be alive.
//
// `ctx`: `desktop` (desktop.ps1 runner), `check`, `note`, `conn()` (the API's address and token),
// `debugPort` (the WebView2 DevTools port of the run). It leaves the app quit: the caller starts it again.

import { spawnSync } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";
import { connect } from "./cdp.mjs";
import { until } from "./poll.mjs";

const SURVIVAL_MS = 5_000;

function powershell(command) {
  return spawnSync("powershell", ["-NoProfile", "-Command", command], { encoding: "utf8", timeout: 60_000 }).stdout?.trim() ?? "";
}

/** The browser processes of msedge.exe (no `--type=`: the renderer, GPU and utility children carry one): [{ id, parent, parentName }]. */
function browserProcesses() {
  const out = powershell(
    "$all = @(Get-CimInstance Win32_Process); " +
      "$m = @($all | Where-Object { $_.Name -eq 'msedge.exe' -and $_.CommandLine -notmatch '--type=' } | ForEach-Object { $p = $_.ParentProcessId; [ordered]@{ id = $_.ProcessId; parent = $p; parentName = ($all | Where-Object { $_.ProcessId -eq $p } | Select-Object -First 1).Name } }); " +
      "ConvertTo-Json -InputObject @($m) -Compress",
  );
  return [].concat(JSON.parse(out || "[]"));
}

/** The default handler of https links, as the user's choice records it (the prog id, e.g. MSEdgeHTM). */
function defaultBrowser() {
  const r = spawnSync("reg", ["query", "HKCU\\Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\https\\UserChoice", "/v", "ProgId"], { encoding: "utf8" });
  return /ProgId\s+REG_SZ\s+(\S+)/.exec(r.stdout ?? "")?.[1] ?? "none recorded (Windows falls back to its own default)";
}

/** The main window's page target on the DevTools port. */
async function mainPage(debugPort, appUrl) {
  const list = await (await fetch(`http://127.0.0.1:${debugPort}/json`, { signal: AbortSignal.timeout(5000) })).json();
  return list.find((t) => t.type === "page" && t.webSocketDebuggerUrl && t.url.startsWith(appUrl));
}

export async function browserSurvivesQuit({ desktop, check, note, conn, debugPort }) {
  note(`the default browser's prog id: ${defaultBrowser()}`);
  spawnSync("taskkill", ["/IM", "msedge.exe", "/F", "/T"], { stdio: "ignore" });
  await sleep(2000);
  const before = browserProcesses();
  check("no msedge.exe browser process runs before the link opens", before.length === 0, JSON.stringify(before));

  const target = await until("the main window's page on the DevTools port", async () => (await mainPage(debugPort, conn().url)) ?? false, 60_000, 1500);
  const page = await connect(target.webSocketDebuggerUrl);
  try {
    await page.evaluate(`void window.open("https://example.com/", "_blank")`, true);
  } finally {
    page.close();
  }
  const started = await until("a msedge.exe browser process after the link opened", () => (browserProcesses().length > 0 ? browserProcesses() : false), 60_000, 1000).catch(() => []);
  check("the link started the browser (a msedge.exe browser process)", started.length > 0, JSON.stringify(started));
  note(`the browser's parent process: ${started.map((p) => `${p.parentName ?? "gone"} ${p.parent}`).join(", ") || "none"}`);
  if (started.length === 0) return;

  const chosen = desktop("tray-quit");
  const left = await until(
    "no Puddle process left",
    () => (JSON.parse(desktop("processes", "puddle-app", "puddle", "msb")).length === 0 ? true : false),
    90_000,
    2000,
  ).catch(() => false);
  check("the tray's Quit ended Puddle", chosen === "quit chosen" && left === true, chosen);
  await sleep(SURVIVAL_MS);
  const alive = browserProcesses();
  const survivors = alive.filter((p) => started.some((s) => s.id === p.id));
  check(
    "the browser Puddle's link started is still alive 5 s after Puddle quit",
    survivors.length > 0,
    `started ${started.map((p) => p.id).join(",")}; alive now ${alive.map((p) => p.id).join(",") || "none"}`,
  );
  spawnSync("taskkill", ["/IM", "msedge.exe", "/F", "/T"], { stdio: "ignore" });
}
