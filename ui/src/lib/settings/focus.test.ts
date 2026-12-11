// SPDX-License-Identifier: AGPL-3.0-or-later
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { controlOf, focusSetting } from "./focus.ts";

beforeEach(() => {
  vi.useFakeTimers({
    toFake: ["requestAnimationFrame", "cancelAnimationFrame"],
  });
  Element.prototype.scrollIntoView = vi.fn();
});
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

describe("the control of a setting", () => {
  it("is the element when it takes focus, else the first field inside it", () => {
    document.body.innerHTML =
      '<select id="a"></select><div id="b"><p>text</p><input id="in" /></div><p id="c">plain</p>';
    expect(controlOf("a")?.id).toBe("a");
    expect(controlOf("b")?.id).toBe("in");
    expect(controlOf("c")).toBeNull();
    expect(controlOf("missing")).toBeNull();
  });
});

describe("focusing a setting", () => {
  it("focuses and scrolls to the control at once when it is there", () => {
    document.body.innerHTML = '<input id="set-x" />';
    focusSetting("set-x");
    expect(document.activeElement?.id).toBe("set-x");
    expect(Element.prototype.scrollIntoView).toHaveBeenCalledWith({
      block: "center",
    });
  });

  it("waits for a control that renders later", () => {
    focusSetting("set-late");
    expect(document.activeElement).toBe(document.body);
    document.body.innerHTML = '<input id="set-late" />';
    vi.advanceTimersByTime(40);
    expect(document.activeElement?.id).toBe("set-late");
  });

  it("gives up after the frames it was given, and stops when told to", () => {
    focusSetting("set-never", 3);
    vi.advanceTimersByTime(200);
    document.body.innerHTML = '<input id="set-never" />';
    vi.advanceTimersByTime(200);
    expect(document.activeElement).toBe(document.body);

    const stop = focusSetting("set-stopped");
    stop();
    document.body.innerHTML = '<input id="set-stopped" />';
    vi.advanceTimersByTime(200);
    expect(document.activeElement).toBe(document.body);
  });
});
