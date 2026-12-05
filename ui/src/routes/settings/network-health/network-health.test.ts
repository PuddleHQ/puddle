// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const store = vi.hoisted(() => ({
  report: null as unknown,
  status: "ready" as string,
  reading: false,
  refresh: vi.fn(async () => undefined),
}));
vi.mock("#lib/stores/network-health.svelte.ts", () => ({
  networkHealth: store,
}));

import { report } from "#lib/testing/fake-network.ts";
import Page from "./+page.svelte";

beforeEach(() => {
  store.report = report();
  store.status = "ready";
  store.reading = false;
  store.refresh.mockClear();
});
afterEach(cleanup);

const section = (name: string) =>
  screen.getByRole("heading", { level: 2, name }).closest("section")!;

describe("network health page", () => {
  it("reads the report when it opens and puts focus on the heading", async () => {
    render(Page);
    expect(store.refresh).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(
      screen.getByRole("heading", { level: 1, name: "Network health" }),
    );
  });

  it("shows loading, failure and 'not yet' states plainly", () => {
    store.report = null;
    store.status = "loading";
    render(Page);
    expect(screen.getByText(/Loading/)).toBeInTheDocument();
    cleanup();
    store.status = "failed";
    render(Page);
    expect(screen.getByRole("alert")).toHaveTextContent(/isn't answering/);
    cleanup();
    store.status = "unavailable";
    render(Page);
    expect(screen.getByRole("status")).toHaveTextContent(
      /can't report on the network yet/,
    );
  });

  it("lists the private-access client and DNS suffixes behind the company network", () => {
    const r = report();
    r.company_network = {
      private_access_client: true,
      dns_suffixes: ["corp.example", "ad.example"],
    };
    store.report = r;
    render(Page);
    const card = section("Company network");
    expect(card).toHaveTextContent("One is installed and active");
    expect(card).toHaveTextContent("corp.example, ad.example");
    expect(
      within(card).getByRole("link", { name: /Local destinations/ }),
    ).toHaveAttribute("href", "/settings/network#local-destinations");
  });

  it("collapses what has nothing in it to one line, and shows the state in one sentence", () => {
    const r = report();
    r.proxy.detected = "direct";
    r.proxy.pac_url = null;
    r.proxy.pac_state = "not_used";
    r.pull_proxy.via_upstream = false;
    store.report = r;
    render(Page);
    expect(
      screen.getByText(
        "No proxy (direct connection), no company certificates.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByText("No problems found.")).toBeInTheDocument();
    expect(screen.getByText(/^Nothing found for:/)).toHaveTextContent(
      "Nothing found for: proxy setup, proxy sign-in, company certificates, company network, image downloads, routes.",
    );
    expect(
      screen.queryAllByRole("heading", { level: 2 }).map((h) => h.textContent),
    ).toEqual(["Summary"]);
    expect(screen.queryByText(/None found|None\.|Nothing\./)).toBeNull();
  });

  it("shows a section as soon as it has something, and names only the quiet ones", () => {
    const r = report();
    r.sign_in.stored = [{ proxy: "p:8080", user: "svc-alice" }];
    r.pull_proxy.via_upstream = false;
    store.report = r;
    render(Page);
    expect(
      screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent),
    ).toEqual([
      "Summary",
      "Proxy setup",
      "Signing in to the proxy",
      "Image downloads",
    ]);
    expect(screen.getByText(/^Nothing found for:/)).toHaveTextContent(
      "Nothing found for: company certificates, company network, routes.",
    );
  });

  it("shows a healthy setup: found setup, sign-in method, roots, routes", () => {
    const r = report();
    r.proxy.last_change_at = Date.now() - 3 * 60_000;
    r.proxy.http_proxy = "fb:3128";
    r.proxy.bypass_entries = 1;
    r.sign_in.attempts = [
      {
        proxy: "a:8080",
        scheme: "Negotiate",
        result: "signed_in",
        detail: null,
        at: Date.now(),
      },
      {
        proxy: "b:8080",
        scheme: null,
        result: "not_required",
        detail: "open",
        at: Date.now(),
      },
    ];
    r.roots.certificates = [
      {
        subject: "Corp Root",
        fingerprint: "ab".repeat(32),
        kind: "root",
        not_after: 4102444800000,
        sources: ["LocalMachine\\Root"],
      },
      {
        subject: null,
        fingerprint: "cd".repeat(32),
        kind: "intermediate",
        not_after: 1,
        sources: [],
      },
    ];
    r.routes = [
      {
        scheme: "https",
        host: "github.com",
        port: 443,
        hops: ["PROXY a:8080", "DIRECT"],
        source: "pac",
      },
    ];
    store.report = r;
    render(Page);
    expect(screen.getByText("No problems found.")).toBeInTheDocument();
    const proxy = section("Proxy setup");
    expect(
      within(proxy).getByText("Automatic proxy script (PAC)"),
    ).toBeInTheDocument();
    expect(within(proxy).getByText("fb:3128")).toBeInTheDocument();
    expect(within(proxy).getByText("1 entry")).toBeInTheDocument();
    expect(within(proxy).getByText(/3 minutes ago/)).toBeInTheDocument();
    expect(within(proxy).getByText("None.")).toBeInTheDocument();
    const sign = section("Signing in to the proxy");
    expect(
      within(sign).getByText(/Negotiate \(Kerberos\), NTLM/),
    ).toBeInTheDocument();
    expect(within(sign).getByText("Signed in")).toBeInTheDocument();
    expect(within(sign).getByText("No sign-in needed")).toBeInTheDocument();
    const roots = section("Company certificates");
    expect(within(roots).getByText("Corp Root")).toBeInTheDocument();
    expect(within(roots).getByText("(no name)")).toBeInTheDocument();
    expect(within(roots).getByText("expired")).toBeInTheDocument();
    expect(within(roots).getByText("2100-01-01")).toBeInTheDocument();
    expect(within(roots).getByText("Nothing.")).toBeInTheDocument();
    const routes = section("Routes chosen");
    expect(
      within(routes).getByText("https://github.com:443"),
    ).toBeInTheDocument();
    expect(within(routes).getByText("a:8080, then direct")).toBeInTheDocument();
    expect(within(routes).getByText("Proxy script (PAC)")).toBeInTheDocument();
    expect(within(section("Image downloads")).getAllByText("Yes")).toHaveLength(
      2,
    );
  });

  it("says plainly when a state is one this version of Puddle cannot name", () => {
    const r = report();
    r.proxy.detected = "unknown";
    r.proxy.mode = "unknown";
    r.sign_in.attempts = [
      { proxy: "p:1", scheme: null, result: "unknown", detail: null, at: 1 },
    ];
    r.roots.certificates = [
      {
        subject: "Odd",
        fingerprint: "ab".repeat(32),
        kind: "unknown",
        not_after: 4102444800000,
        sources: [],
      },
    ];
    r.routes = [
      {
        scheme: "https",
        host: "github.com",
        port: 443,
        hops: ["DIRECT"],
        source: "unknown",
      },
    ];
    store.report = r;
    render(Page);
    expect(
      within(section("Proxy setup")).getByText(
        "A kind of setup this version of Puddle doesn't recognise",
      ),
    ).toBeInTheDocument();
    expect(
      within(section("Proxy setup")).getByText(
        "A source this version of Puddle doesn't recognise",
      ),
    ).toBeInTheDocument();
    expect(
      within(section("Signing in to the proxy")).getByText(
        "An ending this version of Puddle doesn't recognise",
      ),
    ).toBeInTheDocument();
    expect(
      within(section("Company certificates")).getByText("Unknown"),
    ).toBeInTheDocument();
    expect(
      within(section("Routes chosen")).getByText(
        "A way of choosing this version of Puddle doesn't recognise",
      ),
    ).toBeInTheDocument();
  });

  it("names each stored proxy sign-in by proxy and user", () => {
    const r = report();
    r.sign_in.stored = [{ proxy: "p:8080", user: "svc-alice" }];
    store.report = r;
    render(Page);
    const sign = section("Signing in to the proxy");
    expect(within(sign).getByText("p:8080")).toBeInTheDocument();
    expect(within(sign).getByText("svc-alice")).toBeInTheDocument();
  });

  it("shows trouble with a fix for each item, and singular wording", () => {
    const r = report();
    r.proxy.mode = "direct";
    r.proxy.pac_url = null;
    r.proxy.pac_state = "unreachable";
    r.proxy.auto_detect = false;
    r.proxy.dead_proxies = [{ proxy: "d:1", retry_in_secs: 30 }];
    r.sign_in = {
      methods: [],
      stored: [],
      attempts: [
        {
          proxy: "d:1",
          scheme: "Negotiate",
          result: "failed",
          detail: "no ticket",
          at: 1,
        },
      ],
    };
    r.roots = {
      synced: false,
      synced_at: null,
      roots: 0,
      intermediates: 0,
      certificates: [],
      skipped: [
        { subject: "Old", fingerprint: "ee".repeat(32), reason: "expired" },
      ],
      unreadable_stores: ["LM\\Root: access denied"],
      left_out_of_tls: [],
    };
    r.pull_proxy = { active: false, via_upstream: false };
    store.report = r;
    store.status = "unavailable";
    render(Page);
    expect(screen.getByText("3 problems found.")).toBeInTheDocument();
    expect(screen.getAllByText(/What to do:/).length).toBeGreaterThanOrEqual(3);
    expect(screen.getByText(/The latest read failed/)).toBeInTheDocument();
    expect(
      screen.getByText(/It cannot sign in to a proxy on this system/),
    ).toBeInTheDocument();
    expect(
      within(section("Proxy setup")).getByText("30 s"),
    ).toBeInTheDocument();
    expect(
      within(section("Proxy setup")).getByText("None since Puddle started"),
    ).toBeInTheDocument();
    expect(
      within(section("Company certificates")).getByText("Not read yet."),
    ).toBeInTheDocument();
    expect(
      within(section("Company certificates")).getByText(
        "LM\\Root: access denied",
      ),
    ).toBeInTheDocument();
    expect(
      within(section("Company certificates")).getByText(/Old/),
    ).toBeInTheDocument();
  });

  it("lists the certificates left out of Puddle's own TLS checks, with the reason", () => {
    const r = report();
    r.roots.left_out_of_tls = [
      {
        subject: "Corp CA",
        fingerprint: "cd".repeat(32),
        reason: "not usable",
      },
      { subject: null, fingerprint: "ef".repeat(32), reason: "bad key" },
    ];
    store.report = r;
    render(Page);
    expect(screen.getByText("1 problem found.")).toBeInTheDocument();
    const list = within(section("Company certificates"));
    expect(
      list.getByText("Left out of Puddle's own TLS checks"),
    ).toBeInTheDocument();
    expect(list.getByText(/Corp CA/)).toBeInTheDocument();
    expect(list.getByText(/\(no name\)/)).toBeInTheDocument();
    expect(list.getByText(/bad key/)).toBeInTheDocument();
  });

  it("says one problem in the singular, and shows a settings error", () => {
    const r = report();
    r.proxy.settings_error = "no registry";
    store.report = r;
    render(Page);
    expect(screen.getByText("1 problem found.")).toBeInTheDocument();
    expect(
      screen.getByText(/Settings couldn't be read: no registry/),
    ).toBeInTheDocument();
  });

  it("lists a proxy setting Puddle cannot use among the problems, drawn as text", () => {
    const r = report();
    r.proxy.problems = [
      {
        kind: "unusable_setting",
        detail:
          'the HTTPS_PROXY variable ("<b>socks5://p:1080</b>"): unsupported',
      },
    ];
    store.report = r;
    render(Page);
    expect(screen.getByText("1 problem found.")).toBeInTheDocument();
    expect(
      screen.getByText(
        /Puddle can't use part of the proxy settings: the HTTPS_PROXY variable \("<b>socks5/,
      ),
    ).toBeInTheDocument();
  });

  it("draws text from outside as text, and checks again on request", async () => {
    const r = report();
    r.routes = [
      {
        scheme: "https",
        host: "<img src=x>",
        port: 1,
        hops: [],
        source: "bypass",
      },
    ];
    r.sign_in.attempts = [
      {
        proxy: "p:1",
        scheme: null,
        result: "failed",
        detail: "<b>x</b>",
        at: 1,
      },
    ];
    store.report = r;
    render(Page);
    expect(document.querySelector("img")).toBeNull();
    expect(document.querySelector("td b")).toBeNull();
    await fireEvent.click(screen.getByRole("button", { name: "Check again" }));
    expect(store.refresh).toHaveBeenCalledTimes(2);
  });

  it("disables Check again while a read runs", () => {
    store.reading = true;
    render(Page);
    expect(screen.getByRole("button", { name: /Checking/ })).toBeDisabled();
  });

  it("marks a certificate expired once its end passes while the page stays open", async () => {
    const start = Date.UTC(2026, 5, 9, 12, 0, 0);
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
    try {
      vi.setSystemTime(start);
      const r = report();
      r.roots.certificates = [
        {
          subject: "Corp Root",
          fingerprint: "ab".repeat(32),
          kind: "root",
          not_after: start + 10_000,
          sources: [],
        },
      ];
      store.report = r;
      render(Page);
      const roots = section("Company certificates");
      expect(within(roots).getByText("2026-06-09")).toBeInTheDocument();
      expect(within(roots).queryByText("expired")).toBeNull();
      vi.setSystemTime(start + 30_000);
      await vi.advanceTimersByTimeAsync(30_000);
      expect(within(roots).getByText("expired")).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });
});
