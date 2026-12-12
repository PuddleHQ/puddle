// SPDX-License-Identifier: AGPL-3.0-or-later
// The usable run's "restart after a restore" phase: on the installed app, a confirmed restore makes
// the app restart itself, and the new process must outlive the old one and show its main window.
//
// Why it needs the real app: Windows puts Puddle in a kill-on-close job and the restart spawns the
// successor inside it, so unless the old process lets go of the job first (shell.rs
// `restart_outside_job`) the successor dies the moment the old one exits. The unit test replaces the
// restart with a closure, so only a real install shows it. The app here is started without
// `--at-login`, so a successor with no visible main window is a restart that hid it.
//
// Steps: a backup is made through the API and uploaded as a restore (preview, then apply in "add"
// mode, which changes nothing that exists); the old process must exit; a new puddle-app process must
// appear and still run 20 s after the old one ended; its API must answer, the restore's result must
// say it was applied, and its main window must be visible.

import { spawnSync } from "node:child_process";
import { readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { GiveUp, until } from "./poll.mjs";

/** How long the successor must keep running after the old process ended. */
const SURVIVAL_MS = 20_000;

/** One `curl.exe` call to the app's API with the bearer token; the body text and the status. */
function curl(conn, args) {
  const run = spawnSync("curl.exe", ["--silent", "--show-error", "--write-out", "\n%{http_code}", "-H", `Authorization: Bearer ${conn.token}`, ...args], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    timeout: 300_000,
  });
  const text = run.stdout ?? "";
  const cut = text.lastIndexOf("\n");
  return { status: Number(text.slice(cut + 1)), body: text.slice(0, cut), error: run.stderr ?? "" };
}

/**
 * Runs the phase. `ctx`: `id` (the running workspace), `oldPid` (the app's process), `api`, `conn()`
 * (the API's address and token now), `desktop` (desktop.ps1 action runner), `mainTitle` (the main
 * window's title pattern), `check`, `note`, and `adopt(pid)` (makes the successor the run's app and
 * connects to its API).
 */
export async function restartAfterRestore(ctx) {
  const { id, oldPid, api, conn, desktop, mainTitle, check, note, adopt } = ctx;
  const pids = () => JSON.parse(desktop("processes", "puddle-app")).map((p) => p.id);
  const file = join(tmpdir(), `puddle-restore-${Date.now()}.tar.gz`);

  const made = curl(conn(), ["-X", "POST", "-o", file, `${conn().url}/api/backup`]);
  check("a backup is made through the API", made.status === 200, `${made.status} ${made.error.slice(0, 200)}`);
  const preview = curl(conn(), ["-X", "POST", "-H", "Content-Type: application/gzip", "--data-binary", `@${file}`, `${conn().url}/api/restore/preview`]);
  const staging = (() => {
    try {
      return JSON.parse(preview.body).staging_id;
    } catch {
      return undefined;
    }
  })();
  rmSync(file, { force: true });
  check("the backup is read back as a restore preview", preview.status === 200 && Boolean(staging), `${preview.status} ${preview.body.slice(0, 200)}`);
  if (!staging) return;

  const applied = await api("POST", "/api/restore/apply", { staging_id: staging, mode: "add" });
  check("the restore is confirmed and asks for the app to restart", applied.status === 200 && applied.json?.restart_required === true, `${applied.status} ${applied.body.slice(0, 200)}`);
  if (applied.status !== 200) return;

  // The old process stops the workspace's machine, then exits and starts the successor.
  const ended = await until("the old puddle-app to exit", () => !pids().includes(oldPid), 240_000, 1000).then(() => true, () => false);
  check("the old puddle-app process exits to restart", ended, `pid ${oldPid}`);
  const endedAt = Date.now();
  const successor = await until("a new puddle-app process", () => pids().find((p) => p !== oldPid), 90_000, 500).catch(() => undefined);
  check("a new puddle-app process starts", successor !== undefined, `pid ${successor ?? "none"} (old ${oldPid})`);
  if (successor === undefined) return;
  await sleep(Math.max(0, SURVIVAL_MS - (Date.now() - endedAt)));
  check(
    `the new process is still running ${SURVIVAL_MS / 1000} s after the old one ended`,
    pids().includes(successor),
    `pid ${successor}; puddle-app now: ${pids().join(", ") || "none"}`,
  );
  if (!pids().includes(successor)) return;

  await adopt(successor);
  const result = await until("the restore's result", async () => (await api("GET", "/api/restore/result")).json?.result ?? false, 60_000, 1000).catch(() => undefined);
  check("the restart applied the restore", result?.applied === true, JSON.stringify(result ?? null).slice(0, 300));
  await api("DELETE", "/api/restore/result").catch(() => {});

  const shown = await until(
    "the successor's main window",
    () => {
      const w = JSON.parse(desktop("window", String(successor), mainTitle, "state"));
      return w.found && w.visible ? w : false;
    },
    60_000,
    1500,
  ).catch(() => JSON.parse(desktop("window", String(successor), mainTitle, "state")));
  check("the new process shows its main window (it was not started with --at-login)", shown.found === true && shown.visible === true, JSON.stringify(shown));

  // The next phase wants the workspace running, which the restart stopped.
  const status = async () => (await api("GET", "/api/workspaces")).json?.workspaces?.find((x) => x.id === id);
  if ((await status())?.status !== "running") await api("POST", `/api/workspaces/${id}/start`);
  const running = await until(
    "the workspace to run again",
    async () => {
      const w = await status();
      if (w && ["crashed", "volume_missing"].includes(w.status)) throw new GiveUp(`the workspace is ${w.status}`);
      return w?.status === "running" && !w.busy ? w : false;
    },
    300_000,
    2000,
  ).catch(async () => await status());
  check("the workspace runs again after the restart", running?.status === "running", `status ${running?.status}, busy ${running?.busy}`);
  note(`successor pid ${successor}`);
}
