// SPDX-License-Identifier: AGPL-3.0-or-later
// Hands the runtime token, the results URL and the phase file to ci/msi-install-test/sampler.ps1 in a settings file
// under RUNNER_TEMP (not the uploaded log folder; the sampler deletes it once read) and runs `sampler.ps1 -Detach`,
// which starts the sampler as a scheduled task: the runner ends the processes a step started when the step ends.
// A failure to start it is a warning, never a failed job.
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

const outDir = process.env["INPUT_OUT-DIR"];
fs.mkdirSync(outDir, { recursive: true });
const settings = path.join(process.env.RUNNER_TEMP, "msi-sampler-settings.json");
fs.writeFileSync(
  settings,
  JSON.stringify({
    ACTIONS_RUNTIME_TOKEN: process.env.ACTIONS_RUNTIME_TOKEN || "",
    ACTIONS_RESULTS_URL: process.env.ACTIONS_RESULTS_URL || "",
    MSI_PHASE_FILE: process.env.MSI_PHASE_FILE || "",
    GITHUB_RUN_ATTEMPT: process.env.GITHUB_RUN_ATTEMPT || "",
  }),
  { mode: 0o600 },
);
const script = path.join(process.env.GITHUB_WORKSPACE, "ci", "msi-install-test", "sampler.ps1");
const args = ["-NoProfile", "-File", script, "-Detach", "-SettingsFile", settings, "-OutDir", outDir];
const run = spawnSync("pwsh", args.concat(["-WatchdogMin", process.env["INPUT_WATCHDOG-MINUTES"]]), { stdio: "inherit" });
if (run.error || run.status !== 0) {
  console.log(`::warning::msi-sampler: the sampler did not start (${run.error ? run.error.message : `exit ${run.status}`})`);
}
