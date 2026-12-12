// SPDX-License-Identifier: AGPL-3.0-or-later
// "Sign in to the proxy <host> with your Windows account?" in the inbox: one line and Allow or
// Deny per proxy the network announced, below the request rows.
import { fireEvent, render, screen, within } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";

vi.mock("$app/state", () => ({
  page: {
    get url() {
      return new URL(window.location.href);
    },
  },
}));
vi.mock("#lib/stores/rule-sets.svelte.ts", async (original) =>
  (await import("./inbox-harness.ts")).ruleSetsMock(await original()),
);
vi.mock("#lib/stores/ssh-agent-asks.svelte.ts", async (original) =>
  (await import("./inbox-harness.ts")).sshAgentAsksMock(await original()),
);
vi.mock("#lib/stores/proxy-sign-in-questions.svelte.ts", async (original) =>
  (await import("./inbox-harness.ts")).proxySignInQuestionsMock(
    await original(),
  ),
);
vi.mock("#lib/stores/pending.svelte.ts", async (original) =>
  (await import("./inbox-harness.ts")).pendingMock(await original()),
);

import { proxySignInQuestions } from "#lib/stores/proxy-sign-in-questions.svelte.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";
import InboxPage from "./+page.svelte";
import { h } from "./inbox-harness.ts";
import { installReset, ready, seed, warmUp } from "./inbox-setup.ts";

const { proxyApi, source } = h;

installReset();
await warmUp();

const section = () => screen.findByRole("region", { name: "Proxy sign-in" });

function resetProxy() {
  proxyApi.waiting = [];
  proxyApi.answers = [];
  proxyApi.calls = [];
  proxyApi.down = false;
  proxyApi.nextStatus = null;
  proxySignInQuestions.waiting = [];
}

describe("the proxy sign-in question", () => {
  it("asks about each waiting proxy in one line, and is not 'all quiet'", async () => {
    resetProxy();
    proxyApi.waiting = ["wpad-proxy.test"];
    render(InboxPage);
    const region = await section();
    expect(region).toHaveTextContent(
      "Sign in to the proxy wpad-proxy.test with your Windows account?",
    );
    expect(
      within(region).getByRole("button", {
        name: "Allow signing in to wpad-proxy.test",
      }),
    ).toHaveTextContent("Allow");
    expect(screen.queryByText("All quiet")).toBeNull();
  });

  it("allows or denies, and the question goes", async () => {
    resetProxy();
    proxyApi.waiting = ["a.test", "b.test"];
    render(InboxPage);
    const region = await section();
    await fireEvent.click(
      within(region).getByRole("button", {
        name: "Allow signing in to a.test",
      }),
    );
    await fireEvent.click(
      within(region).getByRole("button", { name: "Deny signing in to b.test" }),
    );
    await vi.waitFor(() =>
      expect(proxyApi.calls.filter((c) => c.startsWith("PUT"))).toEqual([
        "PUT a.test true",
        "PUT b.test false",
      ]),
    );
    await screen.findByText("All quiet");
  });

  it("says when the answer could not be kept, and keeps the question", async () => {
    resetProxy();
    proxyApi.waiting = ["a.test"];
    render(InboxPage);
    const region = await section();
    proxyApi.nextStatus = 500;
    await fireEvent.click(
      within(region).getByRole("button", { name: "Deny signing in to a.test" }),
    );
    await vi.waitFor(() =>
      expect(toasts.items.map((t) => t.message)).toContain(
        "Puddle couldn't keep the answer for a.test. Refused.",
      ),
    );
    expect(region.querySelector('[data-proxy-host="a.test"]')).not.toBeNull();
  });

  it("shows a question that arrives while the page is open, below the rows", async () => {
    resetProxy();
    seed();
    await ready();
    expect(screen.queryByRole("region", { name: "Proxy sign-in" })).toBeNull();
    proxyApi.waiting = ["late.test"];
    source.emit({ type: "proxy_sign_in_asked", host: "late.test" });
    const region = await section();
    const firstRow = document.querySelector("li.req") as Node;
    expect(
      region.compareDocumentPosition(firstRow) &
        Node.DOCUMENT_POSITION_PRECEDING,
    ).toBeTruthy();
  });
});
