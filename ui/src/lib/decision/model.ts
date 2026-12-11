// SPDX-License-Identifier: AGPL-3.0-or-later
// The four-outcome model of an approve or deny (rules spec R-15), as pure functions: effect x scope x
// match x duration go in, the `DecisionRequest` body of the API comes out. No UI layout is in
// here, so another control (four buttons, a pie menu) can be built on it. The one rule it
// enforces: a decision for every workspace is never built without `confirmed`.
import type { components } from "#lib/api/schema.d.ts";
import type { Fill } from "#lib/rules/fill.ts";

export type Effect = components["schemas"]["Effect"];
export type Scope = components["schemas"]["ScopeChoice"];
export type DecisionBody = components["schemas"]["DecisionRequest"];
export type Match = "exact" | "suffix";

/** Seconds, or `null` for permanent. */
export type DurationSecs = number | null;

export interface DurationOption {
  secs: DurationSecs;
  /** In the options form: "How long". */
  label: string;
  /** In a sentence: "allowed ... for 8 hours". */
  phrase: string;
}

/** Permanent (the default), 30 minutes, 1 hour, 8 hours, 1 day, 7 days. */
export const DURATIONS: readonly DurationOption[] = [
  { secs: null, label: "Permanently", phrase: "permanently" },
  { secs: 1800, label: "30 minutes", phrase: "for 30 minutes" },
  { secs: 3600, label: "1 hour", phrase: "for 1 hour" },
  { secs: 28_800, label: "8 hours", phrase: "for 8 hours" },
  { secs: 86_400, label: "1 day", phrase: "for 1 day" },
  { secs: 604_800, label: "7 days", phrase: "for 7 days" },
];

/** The menus behind Allow and Deny: 30 minutes, 1 hour, 1 day, forever (the plain click is forever too). */
export const QUICK_DURATIONS: readonly DurationOption[] = [
  1800,
  3600,
  86_400,
  null,
].map((secs) => DURATIONS.find((d) => d.secs === secs)!);

/** A rule set you made, as a place to put the rule instead of a workspace (rules spec R-38). */
export interface RuleSetChoice {
  /** The number of `user:<id>`. */
  id: number;
  name: string;
  /** The set's colour, shown beside its name. */
  fill?: Fill;
  /** On for every workspace that doesn't switch it off: the rule then reaches beyond this one. */
  everywhere: boolean;
}

export interface Choice {
  effect: Effect;
  scope: Scope;
  /** Put the rule into this set instead (`scope` stays `workspace`); `null` for a plain rule. */
  ruleSet: RuleSetChoice | null;
  match: Match;
  durationSecs: DurationSecs;
}

/** What a request is about: the host as the guest asked for it, and the group it sits in. */
export interface Target {
  host: string;
  /** The inbox group's registrable domain (`example.co.uk`), or the IP literal. */
  registrableDomain: string;
  /**
   * A parent below the registrable domain that the "everything under" choice covers instead of
   * `*.<registrable domain>` (a group action's narrowest shared parent, with its leading dot).
   */
  parent?: string;
  /**
   * Whether the server would accept `*.<registrable domain>` for this request (the row's
   * `suffix_offer_accepted`); `false` hides the suffix offer. Left out means unknown: offered.
   */
  suffixAccepted?: boolean;
}

/** R-15's defaults: this workspace, the exact host, permanent. Never widened implicitly. */
export function narrowest(effect: Effect): Choice {
  return {
    effect,
    scope: "workspace",
    ruleSet: null,
    match: "exact",
    durationSecs: null,
  };
}

/** The narrowest choice for how long: what a duration menu item decides. */
export function narrowestFor(
  effect: Effect,
  durationSecs: DurationSecs,
): Choice {
  return { ...narrowest(effect), durationSecs };
}

/** Ctrl+click's choice: every workspace, the exact host, permanent. Still needs the confirmation. */
export function everywhere(effect: Effect): Choice {
  return { ...narrowest(effect), scope: "global" };
}

/**
 * The suffix a "everything under ..." choice would send, or `null` when there is none: the host
 * is already the registrable domain, the host is an IP literal (no names under it), or the server
 * would refuse the registrable domain's suffix (`*.amazonaws.com`).
 */
export function suffixFor(target: Target): string | null {
  const host = target.host.toLowerCase();
  if (target.parent !== undefined) {
    return host.endsWith(target.parent.toLowerCase()) ? target.parent : null;
  }
  if (target.suffixAccepted === false) return null;
  const domain = target.registrableDomain.toLowerCase();
  if (host === domain || isIpLiteral(host) || isIpLiteral(domain)) return null;
  if (!host.endsWith(`.${domain}`)) return null;
  return `.${domain}`;
}

export function isIpLiteral(host: string): boolean {
  if (host.includes(":")) return true;
  return /^\d{1,3}(\.\d{1,3}){3}$/.test(host);
}

/** True for every choice that reaches beyond the request's own workspace. */
export function needsConfirm(
  choice: Pick<Choice, "scope" | "ruleSet">,
): boolean {
  if (choice.ruleSet !== null) return choice.ruleSet.everywhere;
  return choice.scope === "global";
}

export type BuildError = "confirmation_required" | "no_suffix";

export type Built =
  | { ok: true; effect: Effect; body: DecisionBody }
  | { ok: false; error: BuildError };

/**
 * The call for a choice. A global choice without `confirmed` is refused here, whatever the UI
 * did; a suffix choice for a host that has no suffix is refused too.
 */
export function build(
  choice: Choice,
  target: Target,
  confirmed: boolean,
): Built {
  if (needsConfirm(choice) && !confirmed) {
    return { ok: false, error: "confirmation_required" };
  }
  const body: DecisionBody =
    choice.ruleSet === null
      ? { scope: choice.scope }
      : { scope: "workspace", rule_set: choice.ruleSet.id };
  if (choice.match === "suffix") {
    const suffix = suffixFor(target);
    if (suffix === null) return { ok: false, error: "no_suffix" };
    body.suffix = `*${suffix}`;
  }
  if (choice.durationSecs !== null) body.expires_in_secs = choice.durationSecs;
  return { ok: true, effect: choice.effect, body };
}

export function durationPhrase(secs: DurationSecs): string {
  return DURATIONS.find((d) => d.secs === secs)?.phrase ?? `for ${secs} s`;
}

/** The pattern a choice covers, as shown to the user: `*.example.com` or the exact host. */
export function patternLabel(choice: Choice, target: Target): string {
  if (choice.match === "suffix") {
    const suffix = suffixFor(target);
    if (suffix !== null) return `*${suffix}`;
  }
  return target.host;
}

/** "Allow *.example.com for every workspace, permanently", for the confirm dialog and toasts. */
export function describe(
  choice: Choice,
  target: Target,
  workspace: string,
): string {
  const verb = choice.effect === "allow" ? "Allow" : "Deny";
  const when = durationPhrase(choice.durationSecs);
  if (choice.ruleSet !== null) {
    const reach = choice.ruleSet.everywhere
      ? "which is on for every workspace"
      : `which is on for ${workspace}`;
    return `${verb} ${patternLabel(choice, target)} in rule set ${choice.ruleSet.name} (${reach}), ${when}`;
  }
  const who =
    choice.scope === "global" ? "every workspace" : `workspace ${workspace}`;
  return `${verb} ${patternLabel(choice, target)} for ${who}, ${when}`;
}
