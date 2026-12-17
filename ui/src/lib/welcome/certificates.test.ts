// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { report } from "#lib/testing/fake-network.ts";
import {
  canTrust,
  devCertificateLine,
  MORE_DETAILS,
  PURPOSE,
  rootsLine,
  trustNote,
} from "./certificates.ts";

const roots = (over: Partial<ReturnType<typeof report>["roots"]>) => ({
  roots: { ...report().roots, ...over },
});

describe("the Trust button", () => {
  it("is offered where Windows can be asked and has not been answered yes", () => {
    expect(canTrust("needs_trust")).toBe(true);
    expect(canTrust("trust_declined")).toBe(true);
    for (const status of [
      "trusted",
      "trust_failed",
      "unsupported",
      "not_checked",
      undefined,
    ] as const) {
      expect(canTrust(status), String(status)).toBe(false);
    }
  });
});

describe("the note under the Trust button", () => {
  const press = (over: Partial<Parameters<typeof trustNote>[0]>) => ({
    trusting: false,
    error: null,
    result: null,
    status: "needs_trust" as const,
    ...over,
  });

  it("says what Windows is doing while it waits, then what came of it", () => {
    expect(trustNote(press({ trusting: true }))).toMatch(
      /Security Warning.*taskbar/,
    );
    expect(trustNote(press({}))).toBe("");
    expect(
      trustNote(
        press({ result: { waiting: false, detail: null }, status: "trusted" }),
      ),
    ).toBe("Development certificate trusted.");
    expect(
      trustNote(
        press({
          result: { waiting: false, detail: "os error 5" },
          status: "trust_failed",
        }),
      ),
    ).toBe("Development certificate: couldn't be trusted. Details: os error 5");
  });

  it("says when an earlier dialog is still open, and why a press failed", () => {
    expect(trustNote(press({ result: { waiting: true, detail: null } }))).toBe(
      "Development certificate: not trusted yet. Windows is still waiting for your answer to the Security Warning, which can be behind this window.",
    );
    expect(trustNote(press({ error: "Puddle refused that." }))).toBe(
      "Puddle refused that.",
    );
  });
});

describe("the development certificate line", () => {
  it("says every other state in words, and which of them warns, with a text only where the title leaves something out", () => {
    const cases = [
      [
        "trusted",
        "ok",
        "Development certificate trusted",
        "If Firefox was open when you trusted it, restart Firefox.",
      ],
      ["needs_trust", "info", "Development certificate: not trusted yet", ""],
      [
        "trust_declined",
        "warn",
        "Development certificate: not trusted",
        "You answered No in Windows.",
      ],
      [
        "trust_failed",
        "warn",
        "Development certificate: couldn't be trusted",
        "",
      ],
      [
        "unsupported",
        "info",
        "Development certificate: not trusted on this system yet",
        "",
      ],
    ] as const;
    for (const [status, tone, title, text] of cases) {
      const line = devCertificateLine(status);
      expect(line.tone, status).toBe(tone);
      expect(line.title, status).toBe(title);
      expect(line.text, status).toBe(text);
    }
  });

  it("says what skipping costs, and what to do, in every state that warns", () => {
    for (const status of [
      "needs_trust",
      "trust_declined",
      "trust_failed",
      "unsupported",
    ] as const) {
      expect(devCertificateLine(status).impact, status).toMatch(
        /browser .*warn|not secure/,
      );
    }
    expect(devCertificateLine("needs_trust").remedy).toBe(
      "Windows asks once, in a Security Warning: choose Yes. It trusts only this certificate, for your Windows user.",
    );
    expect(devCertificateLine("trust_failed").remedy).toBe(
      "A company policy may forbid it. Ask your administrator, or click through the browser warning.",
    );
    // The Trust it now button says what to do on a No; a pass has nothing to do.
    expect(devCertificateLine("trust_declined").remedy).toBeUndefined();
    expect(devCertificateLine("trusted").remedy).toBeUndefined();
    expect(devCertificateLine("trusted").impact).toBeUndefined();
  });

  it("keeps every short text short and free of jargon", () => {
    for (const status of [
      "trusted",
      "needs_trust",
      "trust_declined",
      "trust_failed",
      "unsupported",
      undefined,
    ] as const) {
      const line = devCertificateLine(status);
      for (const t of [line.text, line.impact, line.remedy]) {
        if (t === undefined) continue;
        expect(t.split(/(?<=\.)\s/).length, t).toBeLessThanOrEqual(3);
        expect(t).not.toMatch(/development server|HTTPS development/i);
      }
    }
  });

  it("says what the certificate is for, and keeps only how to remove it behind More details", () => {
    expect(PURPOSE).toBe(
      "Puddle makes one certificate for https://localhost, so forwarded workspace pages open without a browser warning. Nothing else uses it.",
    );
    expect(MORE_DETAILS).toBe(
      "To remove it, open 'Manage user certificates' in Windows, go to Trusted Root Certification Authorities, then Certificates, and delete the one for localhost that Puddle made.",
    );
  });

  it("says plainly that nothing was looked at yet", () => {
    for (const status of ["not_checked", undefined] as const) {
      const line = devCertificateLine(status);
      expect(line.tone).toBe("skipped");
      expect(line.title).toBe("Development certificate: not checked yet");
      expect(line.text).toBe("");
      expect(line.impact).toBeUndefined();
    }
  });
});

describe("the company roots line", () => {
  it("waits for the report, and says when it never came", () => {
    expect(rootsLine(null, false).text).toBe(
      "Reading this computer's certificate stores…",
    );
    const failed = rootsLine(null, true);
    expect(failed.title).toBe("Company certificates: not read");
    expect(failed.text).toBe("Puddle couldn't read its certificate report.");
  });

  it("says the stores were not read yet", () => {
    const line = rootsLine(roots({ synced: false, roots: 0 }), false);
    expect(line.tone).toBe("skipped");
    expect(line.title).toBe("Company certificates: not read yet");
  });

  it("warns when a certificate store could not be read, whatever else was found", () => {
    const one = rootsLine(
      roots({
        synced: true,
        roots: 2,
        unreadable_stores: ["LocalMachine\\Root: access denied"],
      }),
      false,
    );
    expect(one.tone).toBe("warn");
    expect(one.title).toBe("1 certificate store couldn't be read");
    expect(one.text).toMatch(/Network health/);
    const two = rootsLine(
      roots({ synced: true, roots: 0, unreadable_stores: ["a", "b"] }),
      false,
    );
    expect(two.title).toBe("2 certificate stores couldn't be read");
  });

  it("says none were found", () => {
    const line = rootsLine(roots({ synced: true, roots: 0 }), false);
    expect(line.tone).toBe("info");
    expect(line.title).toBe("No company root certificates found");
    expect(line.text).toBe("");
  });

  it("counts the roots workspaces get", () => {
    const one = rootsLine(roots({ synced: true, roots: 1 }), false);
    expect(one.title).toBe("1 root certificate copied from this computer");
    expect(one.tone).toBe("ok");
    const two = rootsLine(roots({ synced: true, roots: 2 }), false);
    expect(two.title).toBe("2 root certificates copied from this computer");
    expect(two.text).toBe("");
    expect(two.impact).toBeUndefined();
  });

  it("names up to three of the roots and counts the rest", () => {
    const cert = (subject: string | null, kind: "root" | "intermediate") => ({
      subject,
      fingerprint: subject ?? "x",
      kind,
      not_after: 0,
      sources: [],
    });
    const line = rootsLine(
      roots({
        synced: true,
        roots: 5,
        certificates: [
          cert("WatchGuard", "root"),
          cert("AutoHotkey", "root"),
          cert("WatchGuard", "root"),
          cert("HOME-PC", "root"),
          cert("Some Intermediate", "intermediate"),
          cert(null, "root"),
          cert("Corp CA", "root"),
          cert("Lab CA", "root"),
        ],
      }),
      false,
    );
    expect(line.text).toMatch(
      /^Includes WatchGuard, AutoHotkey, HOME-PC and 2 more\.$/,
    );
  });

  it("says no more when two certificates share one name", () => {
    const cert = {
      subject: "Corp CA",
      fingerprint: "a",
      kind: "root" as const,
      not_after: 0,
      sources: [],
    };
    const line = rootsLine(
      roots({
        synced: true,
        roots: 2,
        certificates: [cert, { ...cert, fingerprint: "b" }],
      }),
      false,
    );
    expect(line.text).toBe("Includes Corp CA.");
  });
});
