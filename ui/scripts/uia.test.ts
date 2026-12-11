// SPDX-License-Identifier: AGPL-3.0-or-later
import { spawn } from "node:child_process";
import { afterEach, describe, expect, it } from "vitest";
import { Uia } from "../../crates/puddle-app/e2e/uia.mjs";

// A stand-in for uia.ps1 that speaks its line protocol: "ready", then one JSON line a request.
// A "hang" request gets no answer.
const HELPER = `
const { createInterface } = require("node:readline");
console.log(JSON.stringify({ ready: true }));
createInterface({ input: process.stdin }).on("line", (line) => {
  const { action } = JSON.parse(line);
  if (action !== "hang") console.log(JSON.stringify({ ok: true, action }));
});
`;

const children: ReturnType<typeof spawn>[] = [];

function helper() {
  const child = spawn(process.execPath, ["-e", HELPER], {
    stdio: ["pipe", "pipe", "inherit"],
  });
  children.push(child);
  return child;
}

function gone(child: ReturnType<typeof spawn>) {
  return new Promise((resolve) =>
    child.exitCode !== null || child.signalCode !== null
      ? resolve(undefined)
      : child.once("exit", resolve),
  );
}

/** Holds the event loop, as a run's synchronous spawnSync calls do, so the helper is dead before Node has handled its exit. */
function holdTheEventLoop(ms: number) {
  const end = Date.now() + ms;
  while (Date.now() < end);
}

afterEach(() => {
  for (const child of children.splice(0)) child.kill("SIGKILL");
});

describe("Uia", () => {
  it("answers requests in order", async () => {
    const uia = await Uia.over(helper());
    const [a, b] = await Promise.all([
      uia.call({ action: "find" }),
      uia.call({ action: "dump" }),
    ]);
    expect([a.action, b.action]).toEqual(["find", "dump"]);
    uia.close();
  });

  it("rejects a request made after close, even before Node has seen the helper exit", async () => {
    const uia = await Uia.over(helper());
    uia.close();
    holdTheEventLoop(300);
    await expect(uia.call({ action: "find" }, 5000)).rejects.toThrow(
      "the UI Automation helper has ended",
    );
  });

  it("rejects a request to a helper that died on its own, instead of ending the run with EPIPE", async () => {
    const child = helper();
    const uia = await Uia.over(child);
    child.kill("SIGKILL");
    holdTheEventLoop(300);
    await expect(uia.call({ action: "find" }, 5000)).rejects.toThrow(
      /the UI Automation helper (has ended|ended before it answered)/,
    );
    await gone(child);
    await expect(uia.call({ action: "find" }, 5000)).rejects.toThrow(
      "the UI Automation helper has ended",
    );
  });

  it("answers a waiting request as soon as the helper dies, not at its timeout", async () => {
    const child = helper();
    const uia = await Uia.over(child);
    const waiting = uia.call({ action: "hang" }, 60_000);
    const started = Date.now();
    child.kill("SIGKILL");
    await expect(waiting).rejects.toThrow(
      "the UI Automation helper ended before it answered",
    );
    expect(Date.now() - started).toBeLessThan(10_000);
  });

  it("names a helper that ends before it is ready", async () => {
    const child = spawn(process.execPath, ["-e", "process.exit(3)"], {
      stdio: ["pipe", "pipe", "inherit"],
    });
    await expect(Uia.over(child)).rejects.toThrow(
      "the UI Automation helper did not start",
    );
  });
});
