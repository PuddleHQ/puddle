// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ProxySignInQuestionsStore } from "#lib/stores/proxy-sign-in-questions.svelte.ts";
import { FakeSource } from "#lib/testing/fake-inbox.ts";
import { FakeProxySignInQuestions } from "#lib/testing/fake-proxy-sign-in-questions.ts";
import { stubApi } from "#lib/testing/stub-api.ts";
import ProxySignInAnswers from "./ProxySignInAnswers.svelte";

let api: FakeProxySignInQuestions;
let source: FakeSource;
let store: ProxySignInQuestionsStore;

beforeEach(() => {
  api = new FakeProxySignInQuestions();
  source = new FakeSource();
  store = new ProxySignInQuestionsStore(stubApi(api), source, () => {});
});
afterEach(cleanup);

const list = () =>
  screen.findByRole("list", { name: "Windows sign-in answers" });

describe("ProxySignInAnswers", () => {
  it("lists each answer by host and removes one", async () => {
    api.answers = [
      { host: "a.test", allow: true, at: 1 },
      { host: "b.test", allow: false, at: 2 },
    ];
    render(ProxySignInAnswers, { store });
    const shown = await list();
    expect(shown).toHaveTextContent("a.testAllowed");
    expect(shown).toHaveTextContent("b.testDenied");
    await fireEvent.click(
      within(shown).getByRole("button", { name: "Remove the answer for a.test" }),
    );
    await vi.waitFor(() =>
      expect(shown).not.toHaveTextContent("a.test"),
    );
    expect(api.calls).toContain("DELETE a.test");
  });

  it("shows nothing while no answer is kept, and the first one as it comes", async () => {
    render(ProxySignInAnswers, { store });
    await vi.waitFor(() => expect(store.status).toBe("ready"));
    expect(screen.queryByRole("heading", { name: "Windows sign-in" })).toBeNull();
    api.answers = [{ host: "a.test", allow: true, at: 1 }];
    source.emit({ type: "proxy_sign_in_answers_changed" });
    expect(await list()).toHaveTextContent("a.test");
  });

  it("says when the answers cannot be read or one cannot be removed", async () => {
    api.down = true;
    const view = render(ProxySignInAnswers, { store });
    expect(
      await screen.findByText("Couldn't read the Windows sign-in answers."),
    ).toBeTruthy();
    expect(screen.getByText("Puddle's service isn't answering.")).toBeTruthy();
    view.unmount();

    api.down = false;
    api.answers = [{ host: "a.test", allow: true, at: 1 }];
    render(ProxySignInAnswers, { store });
    const shown = await list();
    api.nextStatus = 409;
    await fireEvent.click(
      within(shown).getByRole("button", { name: "Remove the answer for a.test" }),
    );
    expect(
      await screen.findByText(
        "Puddle couldn't remove the answer for a.test. Refused.",
      ),
    ).toBeTruthy();
  });
});
