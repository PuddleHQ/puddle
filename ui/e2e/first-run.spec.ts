// SPDX-License-Identifier: AGPL-3.0-or-later
// The first-run flow against the real API on the fixture backend: the whole way through, a
// blocking finding, skipping, the certificates step with company roots, and the system check
// run again from Settings. Each test has a backend of its own, reset before it.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { APIRequestContext, Page } from "@playwright/test";
import { type Backend, expect, test } from "./fixture";
import {
  watchCsp,
  expectNoAxeViolations,
  staysEmpty,
  staysFalse,
} from "./support";

const auth = (backend: Backend) => ({
  Authorization: `Bearer ${backend.token}`,
});

interface FirstRun {
  completed: boolean;
  completed_at: number | null;
  step: string | null;
}

async function firstRun(
  request: APIRequestContext,
  backend: Backend,
): Promise<FirstRun> {
  const r = await request.get("/api/first-run", { headers: auth(backend) });
  return (await r.json()) as FirstRun;
}

/** An install nobody has been through yet, signed in as the shell would. */
async function freshInstall(page: Page, backend: Backend) {
  await backend.control.reset("first-run");
  await backend.signIn(page);
}

const heading = (page: Page, name: string) =>
  page.getByRole("heading", { level: 1, name });

interface Control {
  role: "link" | "button";
  name: string;
}
interface WalkStep {
  href: string;
  heading: string;
  start?: Control;
  afterStart?: Control;
  continue?: Control;
}
// The pages and what to press on them: the list the page tests and the installed-app walk read too.
const WALK = (
  JSON.parse(
    readFileSync(
      join(import.meta.dirname, "../src/lib/welcome/walk.json"),
      "utf8",
    ),
  ) as { steps: WalkStep[] }
).steps;
const STEPS = WALK.map((step) => [step.href, step.heading] as const);
const walkStep = (heading: string): WalkStep => {
  const step = WALK.find((s) => s.heading === heading);
  if (!step) throw new Error(`no step "${heading}" in walk.json`);
  return step;
};
const control = (page: Page, c: Control) =>
  page.getByRole(c.role, { name: c.name });
/** Presses what takes a person on from the page with this heading. */
const goOn = (page: Page, heading: string) =>
  control(page, walkStep(heading).continue!).click();
/** Starts the system check and waits for its result. */
async function runTheCheck(page: Page) {
  const check = walkStep("System check");
  await control(page, check.start!).click();
  await expect(page.getByText("No problems found.")).toBeVisible();
  await expect(control(page, check.afterStart!)).toBeVisible();
}

const backupFile = {
  name: "puddle-backup.tar.gz",
  mimeType: "application/gzip",
  buffer: Buffer.from("Puddle fake backup: a file the fixture accepts"),
};

test("a backup can be imported from the welcome page, with no mode choice, and the flow is still to run", async ({
  page,
  backend,
  request,
}) => {
  await freshInstall(page, backend);
  await page.goto("/welcome");
  await page.getByRole("link", { name: "Import a backup" }).click();
  await expect(heading(page, "Import a backup")).toBeFocused();
  await backend.control.step({ do: "restore_preview", secrets: ["TOKEN"] });
  await page.getByTestId("import-file").setInputFiles(backupFile);
  await expect(page.getByTestId("import-preview")).toBeVisible();
  await expect(page.getByTestId("restore-part-rules")).toContainText("Rules");
  await expect(page.getByTestId("restore-secrets")).toContainText("TOKEN");
  await expect(page.getByRole("radio")).toHaveCount(0);
  await page.getByTestId("import-confirm").click();
  await expect(page.getByTestId("import-waiting")).toContainText(
    "Setup continues after the restart",
  );
  // The first-run flag is not taken over: the flow has still to run.
  await staysFalse(
    page,
    async () => (await firstRun(request, backend)).completed,
  );
});

test("a file that is not a backup is refused on the import page and cannot be confirmed", async ({
  page,
  backend,
}) => {
  await freshInstall(page, backend);
  await page.goto("/welcome/import");
  await page.getByTestId("import-file").setInputFiles({
    name: "notes.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("just some notes"),
  });
  await expect(page.getByTestId("import-problem")).toContainText(
    "not a gzip archive",
  );
  await expect(page.getByTestId("import-confirm")).toHaveCount(0);
});

test("going back from the import page continues to the system check", async ({
  page,
  backend,
}) => {
  await freshInstall(page, backend);
  await page.goto("/welcome/import");
  await page.getByRole("link", { name: "Back" }).click();
  await expect(heading(page, "Welcome to Puddle")).toBeVisible();
  await goOn(page, "Welcome to Puddle");
  await expect(heading(page, "System check")).toBeVisible();
});

test("a fresh install is led through every step and then opens on the workspaces", async ({
  page,
  backend,
  request,
}) => {
  const csp = await watchCsp(page);
  await freshInstall(page, backend);

  await page.goto("/");
  await expect(page).toHaveURL(/\/welcome$/);
  await expect(heading(page, "Welcome to Puddle")).toBeFocused();
  await expect(page).toHaveTitle("Welcome - Puddle");
  // The app's own navigation stays out of the flow.
  await expect(page.getByRole("navigation", { name: "Main" })).toHaveCount(0);
  await expect(
    page.getByRole("listitem").filter({ hasText: "Welcome" }),
  ).toHaveAttribute("aria-current", "step");
  await goOn(page, "Welcome to Puddle");

  // System check: a healthy machine goes on.
  await expect(heading(page, "System check")).toBeVisible();
  // Nothing runs until the person starts it.
  await expect(page.getByRole("list", { name: "Checks" })).toHaveCount(0);
  await runTheCheck(page);
  await expect(
    page.getByRole("list", { name: "Checks" }).getByRole("listitem"),
  ).toHaveCount(5);
  await goOn(page, "System check");

  // Certificates: nothing about a development certificate is known yet, and this machine has no
  // company roots.
  await expect(heading(page, "Certificates")).toBeVisible();
  await expect(
    page.getByText("Development certificate: not checked yet"),
  ).toBeVisible();
  await expect(
    page.getByText("Company certificates: not read yet"),
  ).toBeVisible();
  await goOn(page, "Certificates");

  // Connect: code-server is preselected, direct SSH is off until the trust text is accepted.
  await expect(heading(page, "How do you want to connect?")).toBeVisible();
  await expect(
    page.getByRole("radio", { name: /Built-in VS Code server/ }),
  ).toBeChecked();
  const directSsh = page.getByRole("checkbox", {
    name: /Allow direct SSH by default/,
  });
  await expect(directSsh).not.toBeChecked();
  await directSsh.click();
  const trust = page.getByRole("alertdialog", {
    name: "Allow direct SSH by default?",
  });
  await expect(trust).toBeVisible();
  await expect(directSsh).not.toBeChecked();
  const saved = page.waitForResponse(
    (r) => r.request().method() === "PUT" && r.url().endsWith("/api/settings"),
  );
  await trust.getByRole("button", { name: "Allow by default" }).click();
  await saved;
  await expect(directSsh).toBeChecked();
  const settings = (await (
    await request.get("/api/settings", { headers: auth(backend) })
  ).json()) as { effective: { direct_ssh: { value: boolean } } };
  expect(settings.effective.direct_ssh.value).toBe(true);
  await goOn(page, "How do you want to connect?");

  // Interception: the recommended mode is preselected and Continue keeps it.
  await expect(
    heading(page, "Which hosts should Puddle decrypt?"),
  ).toBeVisible();
  await expect(
    page.getByRole("radio", { name: /except sites known to break/ }),
  ).toBeChecked();
  const more = page.getByText("More details", { exact: true });
  await expect(more).toBeVisible();
  await expect(page.getByText(/own certificate, which/)).toBeHidden();
  await more.click();
  await expect(page.getByText(/own certificate, which/)).toBeVisible();
  const kept = page.waitForResponse(
    (r) =>
      r.request().method() === "PUT" && r.url().endsWith("/api/interception"),
  );
  await goOn(page, "Which hosts should Puddle decrypt?");
  await kept;
  const mode = (await (
    await request.get("/api/interception", { headers: auth(backend) })
  ).json()) as { mode: string; chosen: boolean };
  expect(mode).toMatchObject({ mode: "all_except_curated", chosen: true });

  // Look: a dark theme and compact spacing apply at once.
  await expect(heading(page, "Look")).toBeVisible();
  await page.getByRole("radio", { name: /^Dark/ }).check();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.getByRole("radio", { name: /^Compact/ }).check();
  await expect(page.locator("html")).toHaveAttribute("data-density", "compact");
  await expect(page.getByText("Density saved.")).toBeVisible();
  await page.getByRole("radio", { name: /^Meadow/ }).check();
  await expect(page.locator("html")).toHaveAttribute("data-palette", "meadow");
  await expect(page.getByText("Colours saved.")).toBeVisible();
  await goOn(page, "Look");

  // Done: says where settings live, then opens the workspace list.
  await expect(heading(page, "Setup done")).toBeVisible();
  await expect(
    page.getByText("Feedback: issues of PuddleHQ/puddle on GitHub."),
  ).toBeVisible();
  await goOn(page, "Setup done");
  await expect(page).toHaveURL(/\/workspaces$/);
  await expect(page.getByRole("navigation", { name: "Main" })).toBeVisible();

  // It was shown once: the start page now leads to the workspaces, and the choices stuck.
  await expect
    .poll(async () => (await firstRun(request, backend)).completed)
    .toBe(true);
  await page.goto("/");
  await expect(page).toHaveURL(/\/workspaces$/);
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await staysEmpty(page, csp);
});

test("the Done step downloads the workspace image only when asked and shows it ready", async ({
  page,
  backend,
  request,
}) => {
  await freshInstall(page, backend);
  await page.goto("/welcome/done");
  await expect(heading(page, "Setup done")).toBeVisible();
  const imageState = async () =>
    (
      (await (
        await request.get("/api/image-download", { headers: auth(backend) })
      ).json()) as { state: string }
    ).state;
  // Nothing was fetched by showing the step.
  await expect.poll(imageState).toBe("idle");
  await page.getByRole("button", { name: "Download the image" }).click();
  // The fixture's download is instant; the bytes and Cancel are covered by the unit tests.
  await expect(page.getByRole("status")).toContainText(
    "The workspace image is downloaded",
  );
  await expect.poll(imageState).toBe("ready");
});

test("the Done step starts a scratch workspace and ends on its page, running", async ({
  page,
  backend,
  request,
}) => {
  await freshInstall(page, backend);
  await page.goto("/welcome/done");
  await page.getByRole("button", { name: "Scratch workspace" }).click();
  await expect(page).toHaveURL(/\/workspaces\/(?!new)[^/]+$/);
  await expect(heading(page, "scratch-1")).toBeVisible();
  await expect
    .poll(async () => (await firstRun(request, backend)).completed)
    .toBe(true);
  const response = await request.get("/api/workspaces/scratch-1", {
    headers: auth(backend),
  });
  const body = (await response.json()) as {
    repositories: unknown[];
    status: string;
  };
  expect(body.repositories).toEqual([]);
  await expect
    .poll(async () => {
      const again = await request.get("/api/workspaces/scratch-1", {
        headers: auth(backend),
      });
      return ((await again.json()) as { status: string }).status;
    })
    .toBe("running");
});

test("the Done step opens the create form for a repository", async ({
  page,
  backend,
  request,
}) => {
  await freshInstall(page, backend);
  await page.goto("/welcome/done");
  await page.getByRole("button", { name: "From a repository" }).click();
  await expect(page).toHaveURL(/\/workspaces\/new$/);
  await expect
    .poll(async () => (await firstRun(request, backend)).completed)
    .toBe(true);
});

test("a blocking finding stops the flow until it is fixed, and the report can be copied", async ({
  page,
  backend,
  request,
}) => {
  await freshInstall(page, backend);
  await page.addInitScript(() => {
    const w = window as unknown as { __copied: string[] };
    w.__copied = [];
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async (text: string) => void w.__copied.push(text) },
    });
  });
  const healthy = (await (
    await request.get("/api/doctor", { headers: auth(backend) })
  ).json()) as { ok: boolean; checks: Record<string, unknown>[] };
  const broken = structuredClone(healthy);
  broken.ok = false;
  broken.checks[1] = {
    ...broken.checks[1],
    status: "fail",
    summary: "/dev/kvm doesn't exist",
    finding: "kvm_missing",
    fix: "Turn on virtualization in your UEFI setup.",
    detail: "No such file or directory (os error 2)",
    impact: "Puddle can't start any workspace: KVM isn't available.",
    remedy: "Load KVM for your CPU.",
  };
  await backend.control.step({ do: "doctor", ...broken });

  await page.goto("/welcome/check");
  await page.getByRole("button", { name: "Start system check" }).click();
  await expect(
    page.getByText("1 problem to fix before Puddle can run workspaces."),
  ).toBeVisible();
  // The row explains itself behind closed toggles; the long fix is under More details.
  const row = page
    .getByRole("list", { name: "Checks" })
    .getByRole("listitem")
    .filter({ hasText: "Hypervisor" });
  await expect(row.getByText("Load KVM for your CPU.")).toBeHidden();
  await row.getByText("Remediation").click();
  await expect(row.getByText("Load KVM for your CPU.")).toBeVisible();
  await row.getByText("More details").click();
  await expect(
    row.getByText("Turn on virtualization in your UEFI setup."),
  ).toBeVisible();
  await expect(page.getByRole("link", { name: "Continue" })).toHaveCount(0);

  await page.getByRole("button", { name: "Copy report" }).click();
  await expect(page.getByText("Report copied.")).toBeVisible();
  const copied = await page.evaluate(
    () => (window as unknown as { __copied: string[] }).__copied,
  );
  const report = JSON.parse(copied[0] ?? "{}") as {
    schema_version: number;
    checks: { finding: string | null }[];
  };
  expect(report.schema_version).toBe(1);
  expect(report.checks[1]?.finding).toBe("kvm_missing");

  // Fixed: check again and go on.
  await backend.control.step({ do: "doctor", ...healthy });
  await page.getByRole("button", { name: "Check again" }).click();
  await expect(page.getByText("No problems found.")).toBeVisible();
  await expect(page.getByRole("link", { name: "Continue" })).toBeVisible();
  await expect(page.getByText("Report copied.")).toHaveCount(0);

  // Broken again: leaving does not count as having been through the flow.
  await backend.control.step({ do: "doctor", ...broken });
  await page.getByRole("button", { name: "Check again" }).click();
  await page.getByRole("link", { name: "Leave setup for now" }).click();
  await expect(page).toHaveURL(/\/workspaces$/);
  await staysFalse(
    page,
    async () => (await firstRun(request, backend)).completed,
  );
  // Reopening the setup resumes on the step that was left.
  await page.goto("/");
  await expect(page).toHaveURL(/\/welcome\/check$/);
});

test("skipping the setup ends it for good", async ({
  page,
  backend,
  request,
}) => {
  await freshInstall(page, backend);
  await page.goto("/");
  await page.getByRole("button", { name: "Skip setup" }).click();
  await page
    .getByRole("alertdialog")
    .getByRole("button", { name: "Skip setup" })
    .click();
  await expect(page).toHaveURL(/\/workspaces$/);
  await expect
    .poll(async () => (await firstRun(request, backend)).completed)
    .toBe(true);
  await page.goto("/");
  await expect(page).toHaveURL(/\/workspaces$/);
});

// An install that went through the flow (or skipped it) is what the What's new banner reads as an
// upgrade: GET /api/first-run must then say completed true, with a time and no step to resume.
for (const [how, end] of [
  [
    "finishing it on the last step",
    async (page: Page) => {
      await page.goto("/welcome/done");
      await goOn(page, "Setup done");
    },
  ],
  [
    "skipping it from the first page",
    async (page: Page) => {
      await page.goto("/");
      await page.getByRole("button", { name: "Skip setup" }).click();
      await page
        .getByRole("alertdialog")
        .getByRole("button", { name: "Skip setup" })
        .click();
    },
  ],
] as const) {
  test(`${how} makes GET /api/first-run answer completed true`, async ({
    page,
    backend,
    request,
  }) => {
    await freshInstall(page, backend);
    const before = await firstRun(request, backend);
    expect(before.completed).toBe(false);
    expect(before.completed_at).toBeNull();

    await end(page);
    await expect(page).toHaveURL(/\/workspaces$/);

    await expect
      .poll(async () => (await firstRun(request, backend)).completed)
      .toBe(true);
    const after = await firstRun(request, backend);
    expect(after.completed).toBe(true);
    expect(after.completed_at).toBeGreaterThan(0);
    expect(after.step).toBeNull();
  });
}

test("the certificates step counts the company roots Puddle will add", async ({
  page,
  backend,
  request,
}) => {
  await backend.control.reset("corporate-network");
  const reopened = await request.put("/api/first-run", {
    headers: auth(backend),
    data: { completed: false },
  });
  expect(reopened.ok()).toBe(true);
  await backend.signIn(page);
  await page.goto("/welcome/certificates");
  await expect(
    page.getByText("2 root certificates copied from this computer"),
  ).toBeVisible();
  await expect(
    page.getByText(/From this computer's trust store/),
  ).toBeVisible();
});

test("Trust it now shows a no and a failure in words, and ends the offer after a yes", async ({
  page,
  backend,
  request,
}) => {
  await freshInstall(page, backend);
  await backend.control.step({
    do: "dev_certificate",
    state: "needs_trust",
    trust_answer: "trust_declined",
  });
  await page.goto("/welcome/certificates");
  await expect(
    page.getByText("Development certificate: not trusted yet"),
  ).toBeVisible();
  const trust = page.getByRole("button", { name: "Trust it now" });
  // The reason for the question and what Windows will ask are on the page before the press.
  await expect(
    page.getByText(
      "Puddle makes one certificate for https://localhost, so forwarded workspace pages open without a browser warning. Nothing else uses it.",
    ),
  ).toBeVisible();
  await page.getByText("More details", { exact: true }).click();
  await expect(page.getByText(/Manage user certificates/)).toBeVisible();
  await page.getByText("Remediation", { exact: true }).click();
  await expect(
    page.getByText(/Windows asks once, in a Security Warning/),
  ).toBeVisible();
  await expectNoAxeViolations(page);

  // No in Windows' dialog: the step says so and offers it again.
  await trust.click();
  await expect(page.getByText(/You answered No in Windows/)).toBeVisible();
  await expect(trust).toBeEnabled();

  // A policy refusal: the system's words show and there is nothing to press.
  await backend.control.step({
    do: "dev_certificate",
    state: "trust_declined",
    trust_answer: "trust_failed",
    detail: "Access is denied. (os error 5)",
  });
  await trust.click();
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: "Details: Access is denied. (os error 5)" }),
  ).toContainText("couldn't be trusted");
  await expect(trust).toHaveCount(0);

  // Yes: trusted, and the next read of the state agrees.
  await backend.control.step({
    do: "dev_certificate",
    state: "needs_trust",
  });
  await page.reload();
  await page.getByRole("button", { name: "Trust it now" }).click();
  await expect(
    page.getByText("Development certificate trusted", { exact: true }),
  ).toBeVisible();
  await expect(trust).toHaveCount(0);
  const state = (await (
    await request.get("/api/first-run", { headers: auth(backend) })
  ).json()) as { dev_certificate: string };
  expect(state.dev_certificate).toBe("trusted");
});

test("the certificates step offers no Trust button where nothing can be trusted", async ({
  page,
  backend,
}) => {
  await freshInstall(page, backend);
  await backend.control.step({ do: "dev_certificate", state: "unsupported" });
  await page.goto("/welcome/certificates");
  await expect(
    page.getByText("Development certificate: not trusted on this system yet"),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: "Trust it now" })).toHaveCount(
    0,
  );
});

test("Settings runs the system check again on its own page and leads back", async ({
  page,
  backend,
}) => {
  await backend.signIn(page);
  await page.goto("/settings/this-computer");
  await page.getByRole("link", { name: "Run check again" }).click();
  await expect(page).toHaveURL(/\/welcome\/check\?from=settings$/);
  await expect(page.getByText("No problems found.")).toBeVisible();
  await expect(page.getByRole("list", { name: "Setup steps" })).toHaveCount(0);
  await expect(page.getByRole("link", { name: "Continue" })).toHaveCount(0);
  await page.getByRole("link", { name: "Back to Settings" }).click();
  await expect(page).toHaveURL(/\/settings\/this-computer$/);
});

test("no link on a first-run step leads out of the flow", async ({
  page,
  backend,
}) => {
  await freshInstall(page, backend);
  const open = async (path: string, title: string) => {
    await page.goto(path);
    await expect(heading(page, title)).toBeVisible();
    if (path === "/welcome/check") {
      await runTheCheck(page);
    }
  };
  const links = page.locator("main").getByRole("link");
  for (const [path, title] of STEPS) {
    await open(path, title);
    const count = await links.count();
    for (let i = 0; i < count; i++) {
      await open(path, title);
      const link = links.nth(i);
      const name = (await link.textContent())?.trim();
      await link.click();
      // A client navigation is not done when click() returns, and the start address matches the
      // pattern too: read the address over a settled window so a link that leaves is seen.
      await staysEmpty(
        page,
        async () =>
          /\/welcome(\/|$)/.test(new URL(page.url()).pathname)
            ? []
            : [page.url()],
        `${path}: ${name}`,
      );
    }
  }
});

// One test per step: a scan costs seconds on a loaded host, and the steps together ran out of 30 s.
for (const scheme of ["light", "dark"] as const) {
  for (const [path, title] of STEPS) {
    test(`the ${title} step passes the accessibility scan in the ${scheme} theme`, async ({
      page,
      backend,
    }) => {
      await page.emulateMedia({ colorScheme: scheme });
      await freshInstall(page, backend);
      await page.goto(path);
      await expect(heading(page, title)).toBeVisible();
      if (path === "/welcome/check") {
        await runTheCheck(page);
      }
      if (path === "/welcome/connect") {
        await expect(
          page.getByRole("radio", { name: /Built-in VS Code server/ }),
        ).toBeVisible();
      }
      if (path === "/welcome/interception") {
        await expect(
          page.getByRole("radio", { name: /except sites known to break/ }),
        ).toBeVisible();
      }
      await expectNoAxeViolations(page, path);
    });
  }
}

test("the blocked system check and the form dialog pass the accessibility scan", async ({
  page,
  backend,
  request,
}) => {
  await freshInstall(page, backend);
  const healthy = (await (
    await request.get("/api/doctor", { headers: auth(backend) })
  ).json()) as { ok: boolean; checks: Record<string, unknown>[] };
  healthy.ok = false;
  healthy.checks[1] = {
    ...healthy.checks[1],
    status: "fail",
    summary: "/dev/kvm doesn't exist",
    finding: "kvm_missing",
    fix: "Turn on virtualization in your UEFI setup.",
    detail: "No such file or directory (os error 2)",
    impact: "Puddle can't start any workspace: KVM isn't available.",
    remedy: "Load KVM for your CPU.",
  };
  await backend.control.step({ do: "doctor", ...healthy });
  await page.goto("/welcome/check");
  await page.getByRole("button", { name: "Start system check" }).click();
  await expect(page.getByText(/1 problem to fix/)).toBeVisible();
  for (const label of ["Impact", "Remediation", "More details"]) {
    await page.getByText(label, { exact: true }).first().click();
  }
  await expectNoAxeViolations(page);

  await page.goto("/welcome/done");
  await expect(heading(page, "Setup done")).toBeVisible();
  await expectNoAxeViolations(page);
});
