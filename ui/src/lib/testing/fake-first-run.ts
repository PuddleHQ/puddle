// SPDX-License-Identifier: AGPL-3.0-or-later
// A stand-in for the API's system-check and first-run endpoints, in the shape openapi-fetch returns
// them. Not shipped (tests import it).
import type { FirstRun } from "#lib/stores/first-run.svelte.ts";
import type { DoctorCheck, DoctorReport } from "#lib/welcome/doctor.ts";
import { copy } from "./copy.ts";

export function check(
  id: string,
  title: string,
  over: Partial<DoctorCheck> = {},
): DoctorCheck {
  return {
    id,
    title,
    status: "ok",
    summary: `${title} is fine.`,
    finding: null,
    fix: null,
    detail: null,
    impact: `${title} lets Puddle run workspaces.`,
    remedy: null,
    ...over,
  };
}

export function healthyReport(over: Partial<DoctorReport> = {}): DoctorReport {
  return {
    schema_version: 1,
    puddle_version: "0.1.0",
    os: "linux",
    arch: "x86_64",
    ok: true,
    checks: [
      check("virtualization", "CPU virtualization"),
      check("hypervisor", "Hypervisor"),
      check("test_boot", "Test boot", { summary: "booted in 1.4 s" }),
    ],
    elapsed_ms: 1800,
    ...over,
  };
}

export function brokenReport(): DoctorReport {
  const report = healthyReport({ ok: false });
  report.checks[1] = check("hypervisor", "Hypervisor", {
    status: "fail",
    summary: "/dev/kvm doesn't exist",
    finding: "kvm_missing",
    fix: "Turn on virtualization in your UEFI setup.",
    detail: "No such file or directory (os error 2)",
    impact: "Puddle can't start any workspace: KVM isn't available.",
    remedy: "Load KVM for your CPU.",
  });
  report.checks[2] = check("test_boot", "Test boot", {
    status: "skipped",
    summary: "not checked: no usable hypervisor",
    impact:
      "Not checked, so Puddle can't tell yet whether a workspace can start here.",
    remedy: "Fix any problem above, then check again.",
  });
  return report;
}

export class FakeFirstRun {
  state: FirstRun = {
    completed: false,
    completed_at: null,
    step: null,
    dev_certificate: "not_checked",
  };
  report: DoctorReport = healthyReport();
  /** The status the system check answers with; 503 means this build has none. */
  doctorStatus = 200;
  calls: string[] = [];
  bodies: unknown[] = [];
  down = false;
  /** Holds the next system check until released. */
  hold: Promise<void> | null = null;
  /** Answers `PUT /api/first-run` with a failure. */
  refusePut = false;
  /** What a press of "Trust it now" comes to; the state follows it. */
  trustAnswer: {
    dev_certificate: FirstRun["dev_certificate"];
    detail: string | null;
    waiting: boolean;
  } = { dev_certificate: "trusted", detail: null, waiting: false };
  /** Holds the next trust request until released, like Windows' confirmation left open. */
  holdTrust: Promise<void> | null = null;

  GET = async (path: string) => {
    this.calls.push(`GET ${path}`);
    if (this.down) throw new TypeError("down");
    const response = (status: number) =>
      ({ status, ok: status < 400 }) as Response;
    if (path === "/api/doctor") {
      if (this.hold) await this.hold;
      return this.doctorStatus === 200
        ? { data: copy(this.report), response: response(200) }
        : {
            error: { error: "unavailable", message: "not here" },
            response: response(this.doctorStatus),
          };
    }
    if (path === "/api/first-run") {
      return { data: copy(this.state), response: response(200) };
    }
    throw new Error(`unexpected GET ${path}`);
  };

  PUT = async (path: string, init: { body: unknown }) => {
    this.calls.push(`PUT ${path}`);
    this.bodies.push(init.body);
    if (this.down) throw new TypeError("down");
    const response = (status: number) =>
      ({ status, ok: status < 400 }) as Response;
    if (path !== "/api/first-run") throw new Error(`unexpected PUT ${path}`);
    if (this.refusePut) {
      return {
        error: { error: "newer_settings", message: "newer" },
        response: response(409),
      };
    }
    const body = init.body as {
      completed?: boolean;
      step?: FirstRun["step"];
    };
    if (body.completed !== undefined) {
      this.state = {
        ...this.state,
        completed: body.completed,
        completed_at: body.completed ? 1_700_000_000_000 : null,
        step: null,
      };
    }
    if (body.step && !this.state.completed) {
      this.state = { ...this.state, step: body.step };
    }
    return { data: copy(this.state), response: response(200) };
  };

  POST = async (path: string) => {
    this.calls.push(`POST ${path}`);
    if (this.down) throw new TypeError("down");
    const response = (status: number) =>
      ({ status, ok: status < 400 }) as Response;
    if (path !== "/api/dev-certificate/trust") {
      throw new Error(`unexpected POST ${path}`);
    }
    if (this.holdTrust) await this.holdTrust;
    this.state = {
      ...this.state,
      dev_certificate: this.trustAnswer.dev_certificate,
    };
    return { data: copy(this.trustAnswer), response: response(200) };
  };
}
