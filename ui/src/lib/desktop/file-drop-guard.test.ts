// SPDX-License-Identifier: AGPL-3.0-or-later
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  FILE_DROP_NOTICE,
  FILE_DROP_ZONE,
  guardFileDrops,
} from "./file-drop-guard.ts";

// jsdom has no DragEvent: an Event with the one property the guard reads is what the page gets.
function drag(type: string, types: string[], target: EventTarget) {
  const event = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperty(event, "dataTransfer", { value: { types } });
  target.dispatchEvent(event);
  return event;
}

let stop = () => {};
afterEach(() => {
  stop();
  document.body.replaceChildren();
});

function guarded() {
  const notify = vi.fn();
  stop = guardFileDrops(window, notify);
  return notify;
}

describe("guardFileDrops", () => {
  it("cancels a file drop outside a zone and says where files go", () => {
    const notify = guarded();
    expect(drag("dragover", ["Files"], document.body).defaultPrevented).toBe(
      true,
    );
    expect(drag("drop", ["Files"], document.body).defaultPrevented).toBe(true);
    expect(notify.mock.calls).toEqual([[FILE_DROP_NOTICE]]);
  });

  it("leaves a drag inside the page alone", () => {
    const notify = guarded();
    expect(
      drag("dragover", ["text/plain"], document.body).defaultPrevented,
    ).toBe(false);
    expect(drag("drop", ["text/plain"], document.body).defaultPrevented).toBe(
      false,
    );
    expect(notify).not.toHaveBeenCalled();
  });

  it("leaves a file drop on a marked zone to the zone", () => {
    const notify = guarded();
    const zone = document.createElement("div");
    zone.setAttribute(FILE_DROP_ZONE, "");
    document.body.append(zone);
    expect(drag("drop", ["Files"], zone).defaultPrevented).toBe(false);
    expect(notify).not.toHaveBeenCalled();
  });

  it("stops guarding once removed", () => {
    const notify = guarded();
    stop();
    expect(drag("drop", ["Files"], document.body).defaultPrevented).toBe(false);
    expect(notify).not.toHaveBeenCalled();
  });
});
