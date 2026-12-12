// SPDX-License-Identifier: AGPL-3.0-or-later
// Starts ci/msi-install-test/sampler.ps1 detached and returns. A failure to start it is a warning, never a failed job.
// The sampler's own output goes to sampler-console.log beside sampler.log (a script error shows there).
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

const outDir = process.env["INPUT_OUT-DIR"];
fs.mkdirSync(outDir, { recursive: true });
const script = path.join(process.env.GITHUB_WORKSPACE, "ci", "msi-install-test", "sampler.ps1");
try {
  const out = fs.openSync(path.join(outDir, "sampler-console.log"), "a");
  const child = spawn(
    "pwsh",
    ["-NoProfile", "-File", script, "-OutDir", outDir, "-WatchdogMin", process.env["INPUT_WATCHDOG-MINUTES"]],
    { detached: true, stdio: ["ignore", out, out], windowsHide: true },
  );
  child.on("error", (e) => console.log(`::warning::msi-sampler: ${e.message}`));
  child.unref();
  console.log(`msi-sampler: started pid ${child.pid}, writing ${path.join(outDir, "sampler.log")}`);
} catch (e) {
  console.log(`::warning::msi-sampler: ${e.message}`);
}
