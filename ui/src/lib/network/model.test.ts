// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import {
  DETECTED_LABEL,
  MODE_LABEL,
  PAC_STATE_LABEL,
  ROOT_KIND_LABEL,
  ROUTE_SOURCE_LABEL,
  SIGN_IN_LABEL,
  attemptKey,
  expiryText,
  findings,
  fixedProxies,
  hopsText,
  methodLabel,
  problemSummary,
  problems,
  quietLine,
  shownSections,
  stateSentence,
  waitText,
  type NetworkHealth,
} from "./model.ts";
import { isNetworkChanged, isProxySignInFailed } from "./events.ts";
import { report } from "#lib/testing/fake-network.ts";

const ids = (r: NetworkHealth) => findings(r).map((f) => f.id);

describe("findings", () => {
  it("finds nothing wrong on a healthy report", () => {
    expect(findings(report())).toEqual([]);
    expect(problems(report())).toEqual([]);
    expect(problemSummary([])).toBe("");
  });

  it("names an unreadable system setting and says what to do", () => {
    const r = report();
    r.proxy.settings_error = "registry key missing";
    const [f] = findings(r);
    expect(f).toMatchObject({ id: "settings-error", level: "problem" });
    expect(f?.title).toContain("registry key missing");
    expect(f?.fix).toMatch(/network settings/);
  });

  it("lists a proxy setting Puddle cannot use, and changes it cannot see, with the detail and what to do", () => {
    const r = report();
    r.proxy.problems = [
      {
        kind: "unusable_setting",
        detail: 'the HTTPS_PROXY variable ("socks5://p:1080"): unsupported',
      },
      { kind: "changes_not_noticed", detail: "the registry watch stopped" },
      { kind: "other", detail: "something new" },
    ];
    const found = findings(r);
    expect(found.map((f) => f.id)).toEqual([
      "proxy-problem-0",
      "proxy-problem-1",
      "proxy-problem-2",
    ]);
    expect(found.every((f) => f.level === "problem")).toBe(true);
    expect(found[0]?.title).toContain("HTTPS_PROXY");
    expect(found[0]?.fix).toMatch(/straight out/);
    expect(found[1]?.title).toContain("the registry watch stopped");
    expect(found[1]?.fix).toMatch(/start it again/);
    expect(found[2]?.title).toContain("something new");
    expect(found[2]?.fix).toBeNull();
  });

  it("names a PAC that does not answer, with or without its address", () => {
    const r = report();
    r.proxy.pac_state = "unreachable";
    expect(findings(r)[0]?.title).toContain("http://wpad.corp.example");
    expect(findings(r)[0]?.title).not.toContain("the proxy script");
    r.proxy.pac_url = null;
    expect(findings(r)[0]?.title).toBe("The proxy script isn't answering.");
  });

  it("explains a failed sign-in with the scheme and detail when there are some", () => {
    const r = report();
    r.sign_in.attempts = [
      {
        proxy: "p:8080",
        scheme: "Negotiate",
        result: "failed",
        detail: "no ticket",
        at: 1,
      },
      { proxy: "q:8080", scheme: null, result: "failed", detail: null, at: 2 },
      {
        proxy: "r:8080",
        scheme: "Basic",
        result: "signed_in",
        detail: null,
        at: 3,
      },
      {
        proxy: "s:8080",
        scheme: null,
        result: "not_required",
        detail: null,
        at: 4,
      },
    ];
    const list = findings(r);
    expect(list.map((f) => f.id)).toEqual(["sign-in-p:8080", "sign-in-q:8080"]);
    expect(list[0]?.title).toBe(
      "Signing in to p:8080 failed (Negotiate): no ticket",
    );
    expect(list[1]?.title).toBe("Signing in to q:8080 failed.");
    expect(list[0]?.fix).toMatch(/logged in/);
  });

  it("explains an unsupported sign-in by what Puddle can answer", () => {
    const r = report();
    r.sign_in.attempts = [
      {
        proxy: "p:1",
        scheme: null,
        result: "unsupported",
        detail: "wants Digest",
        at: 1,
      },
    ];
    expect(findings(r)[0]?.title).toContain("wants Digest");
    expect(findings(r)[0]?.fix).toContain("Negotiate (Kerberos), NTLM");
    r.sign_in.methods = [];
    r.sign_in.attempts[0]!.detail = null;
    expect(findings(r)[0]?.title).toBe(
      "p:1 asks for a sign-in Puddle can't give.",
    );
    expect(findings(r)[0]?.fix).toMatch(/no way to sign in/);
  });

  it("tells where to enter a user name and password, or to change the stored one", () => {
    const r = report();
    r.sign_in.attempts = [
      {
        proxy: "p:1",
        scheme: "Basic",
        result: "failed",
        detail: null,
        at: 1,
      },
    ];
    expect(findings(r)[0]?.fix).toContain(
      "enter them in Settings, Network, Proxy sign-in",
    );
    r.sign_in.stored = [{ proxy: "p:1", user: "alice" }];
    expect(findings(r)[0]?.fix).toContain(
      "change it in Settings, Network, Proxy sign-in",
    );
    expect(findings(r)[0]?.fix).toContain("alice");
    r.sign_in.attempts[0]!.result = "unsupported";
    expect(findings(r)[0]?.fix).toContain("Proxy sign-in");
  });

  it("reports unreadable stores with a count, and does not also say the roots are unread", () => {
    const r = report();
    r.roots.synced = false;
    r.roots.unreadable_stores = ["A: denied"];
    expect(ids(r)).toEqual(["unreadable-stores"]);
    expect(findings(r)[0]?.title).toBe(
      "Puddle couldn't read a certificate store.",
    );
    r.roots.unreadable_stores = ["A: denied", "B: denied"];
    expect(findings(r)[0]?.title).toBe(
      "Puddle couldn't read 2 certificate stores.",
    );
  });

  it("reports company certificates Puddle's own TLS checks left out, in the singular and the plural", () => {
    const r = report();
    expect(ids(r)).toEqual([]);
    r.roots.left_out_of_tls = [
      { subject: "Corp", fingerprint: "aa", reason: "not usable" },
    ];
    expect(ids(r)).toEqual(["roots-left-out-of-tls"]);
    expect(findings(r)[0]?.level).toBe("problem");
    expect(findings(r)[0]?.title).toBe(
      "Puddle can't use a company certificate when it checks the servers it adds your credentials for.",
    );
    r.roots.left_out_of_tls.push({
      subject: null,
      fingerprint: "bb",
      reason: "not usable",
    });
    expect(findings(r)[0]?.title).toBe(
      "Puddle can't use 2 company certificates when it checks the servers it adds your credentials for.",
    );
  });

  it("lists notes after problems: dead proxies, unread roots, skipped roots, pull proxy", () => {
    const r = report();
    r.proxy.dead_proxies = [{ proxy: "b:8080", retry_in_secs: 212 }];
    r.roots.synced = false;
    r.roots.skipped = [{ subject: null, fingerprint: "ff", reason: "expired" }];
    r.pull_proxy = { active: false, via_upstream: false };
    r.proxy.settings_error = "x";
    expect(ids(r)).toEqual([
      "settings-error",
      "dead-b:8080",
      "roots-not-read",
      "roots-skipped",
      "pull-off",
    ]);
    const dead = findings(r).find((f) => f.id === "dead-b:8080");
    expect(dead?.title).toContain("4 min");
    r.roots.skipped.push({ subject: "B", fingerprint: "ee", reason: "x" });
    expect(findings(r).find((f) => f.id === "roots-skipped")?.title).toMatch(
      /^2 certificates were/,
    );
  });

  it("notes image downloads that skip the company proxy only when a proxy was found", () => {
    const r = report();
    r.pull_proxy = { active: true, via_upstream: false };
    expect(ids(r)).toEqual(["pull-direct"]);
    r.proxy.detected = "direct";
    expect(ids(r)).toEqual([]);
  });

  it("does not call an undetected setup a company proxy", () => {
    const r = report();
    r.pull_proxy = { active: true, via_upstream: false };
    r.proxy.detected = "unknown";
    expect(ids(r)).toEqual([]);
  });

  it("has a label for every wire value, the unknown ones included", () => {
    expect(DETECTED_LABEL.unknown).toMatch(/doesn't recognise/);
    expect(ROUTE_SOURCE_LABEL.unknown).toMatch(/doesn't recognise/);
    expect(PAC_STATE_LABEL.unknown).toMatch(/doesn't recognise/);
    expect(MODE_LABEL.unknown).toMatch(/doesn't recognise/);
    expect(SIGN_IN_LABEL.unknown).toMatch(/doesn't recognise/);
    expect(ROOT_KIND_LABEL.unknown).toBe("Unknown");
    expect(ROOT_KIND_LABEL.root).toBe("Root");
    expect(ROOT_KIND_LABEL.intermediate).toBe("Intermediate");
  });

  it("raises no sign-in finding for an ending it cannot name", () => {
    const r = report();
    r.sign_in.attempts = [
      { proxy: "p:1", scheme: null, result: "unknown", detail: null, at: 1 },
    ];
    expect(ids(r)).toEqual([]);
  });

  it("summarises the problems", () => {
    const r = report();
    r.proxy.settings_error = "x";
    r.proxy.pac_state = "unreachable";
    const list = problems(r);
    expect(problemSummary(list)).toMatch(/\(and 1 more\)$/);
    expect(problemSummary(list.slice(0, 1))).toBe(list[0]?.title);
  });
});

describe("words", () => {
  it("writes routes, waits, expiry and methods", () => {
    expect(hopsText([])).toBe("none");
    expect(hopsText(["PROXY a:1", "DIRECT"])).toBe("a:1, then direct");
    expect(waitText(45)).toBe("45 s");
    expect(waitText(-3)).toBe("0 s");
    expect(waitText(180)).toBe("3 min");
    expect(waitText(59.6)).toBe("1 min");
    expect(expiryText(100, 200)).toBe("expired");
    expect(expiryText(4102444800000, 200)).toBe("2100-01-01");
    expect(methodLabel("basic")).toBe("Basic");
    expect(methodLabel("digest")).toBe("digest");
    expect(
      attemptKey({
        proxy: "p:1",
        scheme: null,
        result: "failed",
        detail: null,
        at: 5,
      }),
    ).toBe("p:1|5");
  });

  it("lists fixed proxies once each", () => {
    const r = report();
    expect(fixedProxies(r.proxy)).toEqual([]);
    r.proxy.http_proxy = "a:1";
    r.proxy.https_proxy = "a:1";
    expect(fixedProxies(r.proxy)).toEqual(["a:1"]);
    r.proxy.https_proxy = "b:2";
    expect(fixedProxies(r.proxy)).toEqual(["a:1", "b:2"]);
  });

  it("recognises the proxy_sign_in_failed event and nothing looser", () => {
    expect(
      isProxySignInFailed({
        type: "proxy_sign_in_failed",
        proxy: "proxy.corp:8080",
        scheme: null,
      }),
    ).toBe(true);
    expect(isProxySignInFailed({ type: "proxy_sign_in_failed" })).toBe(false);
    expect(isProxySignInFailed({ type: "network_changed", epoch: 1 })).toBe(
      false,
    );
    expect(isProxySignInFailed(null)).toBe(false);
  });
  it("recognises the network_changed event and nothing looser", () => {
    expect(isNetworkChanged({ type: "network_changed", epoch: 2 })).toBe(true);
    expect(isNetworkChanged({ type: "network_changed" })).toBe(false);
    expect(isNetworkChanged({ type: "rules_changed" })).toBe(false);
    expect(isNetworkChanged(null)).toBe(false);
    expect(isNetworkChanged("network_changed")).toBe(false);
  });

  describe("the short list", () => {
    const direct = () => {
      const r = report();
      r.proxy.detected = "direct";
      r.pull_proxy.via_upstream = false;
      return r;
    };
    it("shows no section for a plain direct connection", () => {
      const r = direct();
      expect(shownSections(r)).toEqual([]);
      expect(quietLine(r)).toBe(
        "Nothing found for: proxy setup, proxy sign-in, company certificates, company network, image downloads, routes.",
      );
      expect(stateSentence(r)).toBe(
        "No proxy (direct connection), no company certificates.",
      );
    });
    it("shows the proxy card when a proxy problem exists on a direct setup", () => {
      const r = direct();
      r.proxy.problems = [
        { kind: "changes_not_noticed", detail: "watcher failed" },
      ];
      expect(shownSections(r)).toContain("proxy");
      expect(quietLine(r)).not.toContain("proxy setup");
    });
    it("shows the proxy card when the proxy script is unreachable", () => {
      const r = direct();
      r.proxy.pac_state = "unreachable";
      expect(shownSections(r)).toContain("proxy");
    });
    it("shows the image downloads section beside its own note", () => {
      const r = direct();
      r.proxy.detected = "system";
      r.pull_proxy.active = true;
      r.pull_proxy.via_upstream = false;
      expect(ids(r)).toContain("pull-direct");
      expect(shownSections(r)).toContain("pull");
      expect(quietLine(r)).not.toContain("image downloads");
    });
    it("shows the sign-in methods whenever a proxy was found", () => {
      const r = direct();
      r.proxy.detected = "env";
      expect(shownSections(r)).toEqual(["proxy", "sign-in", "pull"]);
    });
    it("shows each section as soon as it holds something", () => {
      const cases: [string, (r: ReturnType<typeof direct>) => void][] = [
        ["proxy", (r) => (r.proxy.bypass_entries = 2)],
        ["proxy", (r) => (r.proxy.http_proxy = "p:3128")],
        [
          "proxy",
          (r) => (r.proxy.dead_proxies = [{ proxy: "d:1", retry_in_secs: 5 }]),
        ],
        ["proxy", (r) => (r.proxy.settings_error = "denied")],
        ["sign-in", (r) => (r.sign_in.stored = [{ proxy: "p:1", user: "u" }])],
        ["roots", (r) => (r.roots.unreadable_stores = ["LocalMachine"])],
        [
          "roots",
          (r) =>
            (r.roots.skipped = [
              { subject: null, fingerprint: "ab", reason: "x" },
            ]),
        ],
        ["company", (r) => (r.company_network.dns_suffixes = ["corp.example"])],
        ["company", (r) => (r.company_network.private_access_client = true)],
        ["pull", (r) => (r.pull_proxy.via_upstream = true)],
        [
          "routes",
          (r) =>
            (r.routes = [
              {
                scheme: "https",
                host: "h",
                port: 443,
                hops: [],
                source: "pac",
              },
            ]),
        ],
      ];
      for (const [id, change] of cases) {
        const r = direct();
        change(r);
        expect(shownSections(r)).toEqual([id]);
        expect(quietLine(r)).not.toContain(
          {
            "sign-in": "proxy sign-in",
            roots: "company certificates",
            company: "company network",
            pull: "image downloads",
            routes: "routes",
            proxy: "proxy setup",
          }[id]!,
        );
      }
    });
    it("says nothing about quiet sections when all have something, and counts certificates", () => {
      const r = report();
      r.proxy.bypass_entries = 1;
      r.sign_in.stored = [{ proxy: "p:1", user: "u" }];
      r.roots.unreadable_stores = ["x"];
      r.company_network.dns_suffixes = ["c"];
      r.routes = [
        { scheme: "https", host: "h", port: 443, hops: [], source: "pac" },
      ];
      expect(quietLine(r)).toBe("");
      r.roots.certificates = [
        {
          subject: "A",
          fingerprint: "a",
          kind: "root",
          not_after: 1,
          sources: [],
        },
      ];
      expect(stateSentence(r)).toBe(
        "Automatic proxy script (PAC), 1 company certificate.",
      );
    });
  });
});
