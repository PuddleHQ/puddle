// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { EnvSet } from "#lib/environment/model.ts";
import { secret, variable } from "#lib/testing/fake-environment.ts";
import EnvironmentDialog from "./EnvironmentDialog.svelte";

afterEach(cleanup);

type Submit = (name: string, body: EnvSet) => Promise<string | null>;

function open(
  over: Partial<{
    editing: ReturnType<typeof variable> | null;
    name: string;
    result: string | null;
  }> = {},
) {
  const onSubmit = vi.fn<Submit>(async () => over.result ?? null);
  const view = render(EnvironmentDialog, {
    open: true,
    editing: over.editing ?? null,
    name: over.name ?? "",
    where: "web-shop",
    onSubmit,
  });
  return { onSubmit, ...view };
}

const nameBox = () => screen.getByLabelText("Name") as HTMLInputElement;
const valueBox = () => screen.getByLabelText("Value") as HTMLInputElement;
const hostsBox = () =>
  screen.getByLabelText("Hosts it may be sent to") as HTMLTextAreaElement;
const submit = (label = "Add") =>
  fireEvent.click(screen.getByRole("button", { name: label }));

describe("adding a variable", () => {
  it("says where it applies and sends a plain variable with its value", async () => {
    const { onSubmit } = open();
    expect(
      screen.getByRole("heading", { name: "Add a variable" }),
    ).toBeInTheDocument();
    expect(screen.getByText("Applies to web-shop.")).toBeInTheDocument();
    await fireEvent.input(nameBox(), { target: { value: "EDITOR" } });
    await fireEvent.input(valueBox(), { target: { value: "vim" } });
    await submit();
    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith("EDITOR", {
        kind: "plain",
        value: "vim",
      }),
    );
  });

  it("closes when the service accepts it", async () => {
    open();
    await fireEvent.input(nameBox(), { target: { value: "EDITOR" } });
    await submit();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("starts with the name it was given, as when overriding a global variable", () => {
    open({ name: "EDITOR" });
    expect(nameBox()).toHaveValue("EDITOR");
  });

  it("refuses an empty or badly formed name without calling the service", async () => {
    const { onSubmit } = open();
    await submit();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Give the variable a name.",
    );
    await fireEvent.input(nameBox(), { target: { value: "1BAD" } });
    expect(screen.queryByRole("alert")).toBeNull();
    await submit();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "does not start with a digit",
    );
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("shows the service's refusal and stays open", async () => {
    open({ result: "That name is reserved." });
    await fireEvent.input(nameBox(), { target: { value: "PATH" } });
    await submit();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "That name is reserved.",
    );
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });
});

describe("adding a secret", () => {
  async function pickSecret() {
    await fireEvent.click(
      screen.getByRole("radio", { name: /Secret: the workspace never sees/ }),
    );
  }

  it("shows the host, place and swap-limit fields and hides the value as a password", async () => {
    open();
    await pickSecret();
    expect(
      screen.getByRole("heading", { name: "Add a secret" }),
    ).toBeInTheDocument();
    expect(valueBox().type).toBe("password");
    expect(hostsBox()).toBeInTheDocument();
    expect(
      screen.getByText("Written once and never shown again.", { exact: false }),
    ).toBeInTheDocument();
    expect(screen.getByRole("note")).toHaveTextContent("How the swap works");
  });

  it("needs a host", async () => {
    const { onSubmit } = open();
    await pickSecret();
    await fireEvent.input(nameBox(), { target: { value: "TOKEN" } });
    await fireEvent.input(valueBox(), { target: { value: "s3cret" } });
    await submit();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Name at least one host",
    );
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("needs a value when it is new", async () => {
    const { onSubmit } = open();
    await pickSecret();
    await fireEvent.input(nameBox(), { target: { value: "TOKEN" } });
    await fireEvent.input(hostsBox(), { target: { value: "api.example.com" } });
    await submit();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "A new secret needs its value.",
    );
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("sends the hosts lower-cased and de-duplicated, the place and the value", async () => {
    const { onSubmit } = open();
    await pickSecret();
    await fireEvent.input(nameBox(), { target: { value: "TOKEN" } });
    await fireEvent.input(valueBox(), { target: { value: "s3cret" } });
    await fireEvent.input(hostsBox(), {
      target: { value: "API.example.com, api.example.com\n*.example.org" },
    });
    await submit();
    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith("TOKEN", {
        kind: "secret",
        hosts: ["api.example.com", "*.example.org"],
        place: { in: "header" },
        value: "s3cret",
      }),
    );
  });

  it("asks for the parameter name when the secret goes in the query, and sends it", async () => {
    const { onSubmit } = open();
    await pickSecret();
    expect(screen.queryByLabelText("Parameter name")).toBeNull();
    await fireEvent.click(
      screen.getByRole("radio", { name: "In a query parameter" }),
    );
    await fireEvent.input(nameBox(), { target: { value: "KEY" } });
    await fireEvent.input(valueBox(), { target: { value: "v" } });
    await fireEvent.input(hostsBox(), { target: { value: "api.test" } });
    await submit();
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
    await fireEvent.input(screen.getByLabelText("Parameter name"), {
      target: { value: "appid" },
    });
    await submit();
    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith(
        "KEY",
        expect.objectContaining({ place: { in: "query", name: "appid" } }),
      ),
    );
  });

  it("clears a typed value when the user switches between variable and secret", async () => {
    open();
    await fireEvent.input(valueBox(), { target: { value: "typed" } });
    await pickSecret();
    expect(valueBox()).toHaveValue("");
    await fireEvent.input(valueBox(), { target: { value: "hunter2" } });
    await fireEvent.click(
      screen.getByRole("radio", { name: /Variable: the workspace sees/ }),
    );
    expect(valueBox()).toHaveValue("");
  });
});

describe("editing", () => {
  it("shows a plain variable's name (locked) and value, and sends the new value", async () => {
    const { onSubmit } = open({
      editing: variable("MODE", { value: "dev" }),
    });
    expect(
      screen.getByRole("heading", { name: "Edit MODE" }),
    ).toBeInTheDocument();
    expect(nameBox()).toBeDisabled();
    expect(valueBox()).toHaveValue("dev");
    expect(screen.queryByRole("radio")).toBeNull();
    await fireEvent.input(valueBox(), { target: { value: "prod" } });
    await submit("Save");
    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith("MODE", {
        kind: "plain",
        value: "prod",
      }),
    );
  });

  it("shows a secret's hosts and place, never a value, and keeps the value when left empty", async () => {
    const { onSubmit } = open({
      editing: secret("TOKEN", ["a.test", "b.test"], {
        place: { in: "query", name: "appid" },
      }),
    });
    expect(valueBox()).toHaveValue("");
    expect(
      screen.getByText(/Leave it empty to keep the value Puddle holds/),
    ).toBeInTheDocument();
    expect(hostsBox().value).toBe("a.test\nb.test");
    expect(screen.getByLabelText("Parameter name")).toHaveValue("appid");
    await submit("Save");
    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith("TOKEN", {
        kind: "secret",
        hosts: ["a.test", "b.test"],
        place: { in: "query", name: "appid" },
      }),
    );
  });

  it("sends a new value for a secret when one is typed", async () => {
    const { onSubmit } = open({ editing: secret("TOKEN", ["a.test"]) });
    await fireEvent.input(valueBox(), { target: { value: "rotated" } });
    await submit("Save");
    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith(
        "TOKEN",
        expect.objectContaining({ value: "rotated" }),
      ),
    );
  });
});

describe("cancelling", () => {
  it("closes without sending anything, and a secret typed before does not come back", async () => {
    const { onSubmit, rerender } = open();
    await fireEvent.click(
      screen.getByRole("radio", { name: /Secret: the workspace never sees/ }),
    );
    await fireEvent.input(valueBox(), { target: { value: "s3cret" } });
    await fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(onSubmit).not.toHaveBeenCalled();
    await rerender({ open: true });
    expect(valueBox()).toHaveValue("");
  });
});

describe("a late answer", () => {
  it("does not close or refuse a dialog that was reopened meanwhile", async () => {
    let answer: (refusal: string | null) => void = () => {};
    const onSubmit = vi.fn<Submit>(
      () => new Promise((resolve) => (answer = resolve)),
    );
    const { rerender } = render(EnvironmentDialog, {
      open: true,
      editing: null,
      name: "",
      where: "web-shop",
      onSubmit,
    });
    await fireEvent.input(nameBox(), { target: { value: "API_URL" } });
    await submit();
    await rerender({ open: false });
    await rerender({ open: true });
    answer("Too late to matter.");
    await Promise.resolve();
    await Promise.resolve();
    expect(screen.queryByText("Too late to matter.")).toBeNull();
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });
});
