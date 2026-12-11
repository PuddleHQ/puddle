// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { FakeSettings } from "#lib/testing/fake-settings.ts";
import {
  bodyFrom,
  CODE_SERVER_NOTE,
  LOCAL_EXPLAIN,
  MICROSOFT_NOTE,
  microsoftChosenToast,
  MS_POPUP,
  MS_TERMS_URL,
  MS_TERMS_VERSION,
  memorySizes,
  needsMicrosoftConsent,
  parseGrace,
  serverNote,
  serverOf,
} from "./model.ts";

async function view() {
  return (await new FakeSettings().GET("/api/settings"))
    .data as never as Parameters<typeof bodyFrom>[0];
}

describe("the consent wording", () => {
  it("states the download exactly and links Microsoft's server licence", () => {
    expect(MS_POPUP.statement).toBe(
      "Puddle downloads the server from Microsoft",
    );
    expect(MS_TERMS_URL).toBe("https://code.visualstudio.com/license/server");
    expect(MS_TERMS_VERSION).toBe(MS_TERMS_URL);
  });

  it("asks until the exact terms were accepted", () => {
    const at = 1;
    expect(needsMicrosoftConsent({ state: "not_asked" })).toBe(true);
    expect(
      needsMicrosoftConsent({
        state: "declined",
        at,
        terms_version: MS_TERMS_VERSION,
      }),
    ).toBe(true);
    expect(
      needsMicrosoftConsent({ state: "granted", at, terms_version: "older" }),
    ).toBe(true);
    expect(
      needsMicrosoftConsent({
        state: "granted",
        at,
        terms_version: MS_TERMS_VERSION,
      }),
    ).toBe(false);
  });

  it("says why some extensions may be missing in code-server only", () => {
    expect(serverNote("code_server")).toBe(CODE_SERVER_NOTE);
    expect(CODE_SERVER_NOTE).toBe(
      "Extensions come from Open VSX, not Microsoft's Marketplace.",
    );
    expect(serverNote("microsoft")).toBe(MICROSOFT_NOTE);
  });
});

describe("the toast after accepting Microsoft's server", () => {
  it("says what was chosen, the telemetry answer, when the download happens and how to go back", () => {
    for (const on of [true, false]) {
      const text = microsoftChosenToast(on);
      expect(text).toContain("Microsoft's VS Code server is on");
      expect(text).toContain(`telemetry is ${on ? "on" : "off"}`);
      expect(text).toContain(
        "downloads the server from Microsoft the next time",
      );
      expect(text).toContain("go back to code-server in Settings");
    }
  });
});

describe("the host-loopback toggle help", () => {
  it("says turning it on exposes the host's local services and other workspaces' forwarded ports", () => {
    expect(LOCAL_EXPLAIN.loopback).toMatch(/127\.0\.0\.1/);
    expect(LOCAL_EXPLAIN.loopback).toContain(
      "ports other workspaces forwarded to this computer",
    );
  });
});

describe("the company-network toggle help", () => {
  it("says the signals are read on Windows only, so elsewhere the switch changes nothing", () => {
    expect(LOCAL_EXPLAIN.company_network).toContain(
      "reads those signals on Windows only",
    );
  });
});

describe("choices", () => {
  it("serverOf defaults to code-server", async () => {
    const v = await view();
    expect(serverOf(v)).toBe("code_server");
    expect(
      serverOf({
        ...v,
        vscode_server: { ...v.vscode_server, server: "microsoft" },
      }),
    ).toBe("microsoft");
  });

  it("memory sizes include a non-standard value in order", () => {
    expect(memorySizes(8192).map((s) => s.label)).toEqual([
      "2 GiB",
      "4 GiB",
      "8 GiB",
      "12 GiB",
      "16 GiB",
      "24 GiB",
      "32 GiB",
    ]);
    expect(memorySizes(3000).map((s) => s.value)).toEqual([
      2048, 3000, 4096, 8192, 12288, 16384, 24576, 32768,
    ]);
  });

  it("grace accepts whole seconds from 30 to a day", () => {
    expect(parseGrace(" 300 ")).toEqual({ ok: true, secs: 300 });
    expect(parseGrace("30")).toEqual({ ok: true, secs: 30 });
    expect(parseGrace("86400")).toEqual({ ok: true, secs: 86_400 });
    for (const bad of ["", "abc", "1.5", "-5", "29", "86401"]) {
      expect(parseGrace(bad).ok, bad).toBe(false);
    }
    expect(parseGrace("5")).toEqual({
      ok: false,
      message: "Use between 30 and 86400 seconds.",
    });
    expect(parseGrace("x")).toEqual({
      ok: false,
      message: "Enter a whole number of seconds.",
    });
  });
});

describe("bodyFrom", () => {
  it("merges a patched editor field into the stored editor group", async () => {
    const v = await view();
    v.workspace_defaults.editor = {
      ...v.workspace_defaults.editor,
      colour_theme: "Solarized",
      font_size: null,
    } as never;
    const body = bodyFrom(v, { layer: { editor: { font_size: 16 } } });
    expect(body.workspace_defaults.editor).toMatchObject({
      colour_theme: "Solarized",
      font_size: 16,
    });
  });

  it("keeps what is stored and replaces only the patched parts", async () => {
    const v = await view();
    const body = bodyFrom(v, {
      layer: { memory: 4096 },
      server: { telemetry: true },
      ui: { sound: true },
    });
    expect(body.workspace_defaults.memory).toBe(4096);
    expect(body.workspace_defaults.zoom_hotkeys).toBeNull();
    expect(body.vscode_server).toEqual({
      server: null,
      telemetry: true,
      auto_update: null,
    });
    expect(body.ui.sound).toBe(true);
    expect(bodyFrom(v)).toEqual({
      workspace_defaults: v.workspace_defaults,
      vscode_server: v.vscode_server,
      ui: v.ui,
      tools: v.tools,
      limits: v.limits,
      revision: v.revision,
    });
    expect(bodyFrom(v, { limits: { max_cpus: 6 } }).limits).toEqual({
      max_cpus: 6,
    });
  });
});
