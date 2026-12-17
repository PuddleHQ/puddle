// SPDX-License-Identifier: AGPL-3.0-or-later
// What the certificates step says: the development certificate (what Puddle knows about it) and
// the company roots workspaces get. Words only; the page decides the layout.
import type { components } from "#lib/api/schema.d.ts";
import type { NetworkHealth } from "#lib/network/model.ts";
import type { DoctorStatus } from "./doctor.ts";

export type DevCertificate = components["schemas"]["DevCertificate"];

export interface Line {
  /** Drawn like a check of the system check: `ok`, `info`, `warn`, or `skipped` for "not looked at". */
  tone: Extract<DoctorStatus, "ok" | "info" | "warn" | "skipped">;
  title: string;
  text: string;
  /** What a state that is not fine means for the person, behind a closed toggle. Absent where there is nothing to add. */
  impact?: string;
  /** What to do about it, behind a closed toggle. Absent where there is nothing to do. */
  remedy?: string;
}

/** Whether the step offers the Trust button: Windows can be asked, and the user has not said yes. */
export function canTrust(status: DevCertificate | undefined): boolean {
  return status === "needs_trust" || status === "trust_declined";
}

/** What the last press of "Trust it now" left to say, for the status line under the button. */
export function trustNote(press: {
  trusting: boolean;
  error: string | null;
  result: { waiting: boolean; detail: string | null } | null;
  status: DevCertificate | undefined;
}): string {
  if (press.trusting) {
    return "The Security Warning can open behind this window: look for it in the taskbar.";
  }
  if (press.error !== null) return press.error;
  if (press.result === null) return "";
  const parts = [`${devCertificateLine(press.status).title}.`];
  if (press.result.waiting) {
    parts.push(
      "Windows is still waiting for your answer to the Security Warning, which can be behind this window.",
    );
  }
  if (press.result.detail !== null)
    parts.push(`Details: ${press.result.detail}`);
  return parts.join(" ");
}

/** What the step is for, in one place the page shows above the lines. */
export const PURPOSE =
  "Puddle makes one certificate for https://localhost, so forwarded workspace pages open without a browser warning. Nothing else uses it.";

/** The text behind the page's "More details" toggle: how to undo the trust. */
export const MORE_DETAILS =
  "To remove it, open 'Manage user certificates' in Windows, go to Trusted Root Certification Authorities, then Certificates, and delete the one for localhost that Puddle made.";

/** The line about the development certificate: what Puddle uses and whether the browser trusts it. */
export function devCertificateLine(status: DevCertificate | undefined): Line {
  switch (status) {
    case "trusted":
      return {
        tone: "ok",
        title: "Development certificate trusted",
        text: "If Firefox was open when you trusted it, restart Firefox.",
      };
    case "needs_trust":
      return {
        tone: "info",
        title: "Development certificate: not trusted yet",
        text: "",
        impact:
          "A workspace app opened at https://localhost shows a 'not secure' warning, and features that need a secure address may not work.",
        remedy:
          "Windows asks once, in a Security Warning: choose Yes. It trusts only this certificate, for your Windows user.",
      };
    case "trust_declined":
      return {
        tone: "warn",
        title: "Development certificate: not trusted",
        text: "You answered No in Windows.",
        impact: "Your browser warns on workspace apps at https://localhost.",
      };
    case "trust_failed":
      return {
        tone: "warn",
        title: "Development certificate: couldn't be trusted",
        text: "",
        impact: "Your browser warns on workspace apps at https://localhost.",
        remedy:
          "A company policy may forbid it. Ask your administrator, or click through the browser warning.",
      };
    case "unsupported":
      return {
        tone: "info",
        title: "Development certificate: not trusted on this system yet",
        text: "",
        impact: "Your browser warns on workspace apps at https://localhost.",
      };
    default:
      return {
        tone: "skipped",
        title: "Development certificate: not checked yet",
        text: "",
      };
  }
}

const plural = (n: number, one: string, many: string): string =>
  n === 1 ? one : many;

/** The line about the company roots, from the network-health report; `null` while it is unread. */
export function rootsLine(
  report: Pick<NetworkHealth, "roots"> | null,
  failed: boolean,
): Line {
  if (report === null) {
    return failed
      ? {
          tone: "skipped",
          title: "Company certificates: not read",
          text: "Puddle couldn't read its certificate report.",
        }
      : {
          tone: "skipped",
          title: "Company certificates",
          text: "Reading this computer's certificate stores…",
        };
  }
  const { roots } = report;
  if (!roots.synced) {
    return {
      tone: "skipped",
      title: "Company certificates: not read yet",
      text: "",
    };
  }
  if (roots.unreadable_stores.length > 0) {
    const n = roots.unreadable_stores.length;
    return {
      tone: "warn",
      title: `${n} certificate ${plural(n, "store", "stores")} couldn't be read`,
      text: "Tools in a workspace may fail on sites your company network inspects. The details are in Network health.",
    };
  }
  if (roots.roots === 0) {
    return {
      tone: "info",
      title: "No company root certificates found",
      text: "",
    };
  }
  const names = [
    ...new Set(
      roots.certificates
        .filter((c) => c.kind === "root" && c.subject)
        .map((c) => c.subject as string),
    ),
  ];
  const shown = names.slice(0, 3);
  const more = names.length - shown.length;
  return {
    tone: "ok",
    title: `${roots.roots} root ${plural(roots.roots, "certificate", "certificates")} copied from this computer`,
    text:
      shown.length === 0
        ? ""
        : `Includes ${shown.join(", ")}${more > 0 ? ` and ${more} more` : ""}.`,
  };
}
