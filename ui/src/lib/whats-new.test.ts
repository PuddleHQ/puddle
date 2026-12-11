// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { decide, releaseNotesUrl } from "./whats-new.ts";

describe("decide", () => {
  it("records a fresh install (first run not through yet) without announcing it", () => {
    expect(decide(null, "0.2.1", false)).toBe("record");
  });
  it("announces an upgrade from a build that stored no version (first run already through)", () => {
    expect(decide(null, "0.3.0", true)).toBe("announce");
    expect(decide("garbage", "0.3.0", true)).toBe("announce");
  });
  it("does nothing when no version is stored and it can't be told whether this is a fresh install", () => {
    expect(decide(null, "0.3.0", null)).toBe("none");
  });
  it("lets a stored version decide whatever the first run says", () => {
    expect(decide("0.2.1", "0.3.0", false)).toBe("announce");
    expect(decide("0.3.0", "0.3.0", true)).toBe("none");
    expect(decide("0.4.0", "0.3.0", true)).toBe("record");
  });
  it("leaves the same version alone", () => {
    expect(decide("0.2.1", "0.2.1", true)).toBe("none");
  });
  it("announces a newer version, compared by number and not by text", () => {
    expect(decide("0.2.1", "0.2.2", true)).toBe("announce");
    expect(decide("0.2.9", "0.10.0", true)).toBe("announce");
    expect(decide("0.9.9", "1.0.0", true)).toBe("announce");
  });
  it("records a downgrade without announcing it", () => {
    expect(decide("0.3.0", "0.2.1", true)).toBe("record");
    expect(decide("1.0.0", "0.9.9", true)).toBe("record");
  });
  it("puts a pre-release before its release", () => {
    expect(decide("0.3.0-beta.1", "0.3.0", true)).toBe("announce");
    expect(decide("0.3.0", "0.3.0-beta.1", true)).toBe("record");
    expect(decide("0.3.0-beta.1", "0.3.0-beta.2", true)).toBe("announce");
    expect(decide("0.3.0-beta.2", "0.3.0-beta.1", true)).toBe("record");
    expect(decide("0.3.0-beta.1", "0.3.0-beta.1", true)).toBe("none");
  });
  it("replaces a stored value it can't read, and does nothing for a running version it can't read", () => {
    expect(decide("garbage", "0.2.1", false)).toBe("record");
    expect(decide("0.2.1", "garbage", true)).toBe("none");
    expect(decide(null, "", true)).toBe("none");
  });
});

describe("releaseNotesUrl", () => {
  it("points at the release tag on GitHub", () => {
    expect(releaseNotesUrl("0.2.1")).toBe(
      "https://github.com/PuddleHQ/puddle/releases/tag/v0.2.1",
    );
  });
});
