// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { decide, releaseNotesUrl } from "./whats-new.ts";

describe("decide", () => {
  it("records a fresh install without announcing it", () => {
    expect(decide(null, "0.2.1")).toBe("record");
  });
  it("leaves the same version alone", () => {
    expect(decide("0.2.1", "0.2.1")).toBe("none");
  });
  it("announces a newer version, compared by number and not by text", () => {
    expect(decide("0.2.1", "0.2.2")).toBe("announce");
    expect(decide("0.2.9", "0.10.0")).toBe("announce");
    expect(decide("0.9.9", "1.0.0")).toBe("announce");
  });
  it("records a downgrade without announcing it", () => {
    expect(decide("0.3.0", "0.2.1")).toBe("record");
    expect(decide("1.0.0", "0.9.9")).toBe("record");
  });
  it("puts a pre-release before its release", () => {
    expect(decide("0.3.0-beta.1", "0.3.0")).toBe("announce");
    expect(decide("0.3.0", "0.3.0-beta.1")).toBe("record");
    expect(decide("0.3.0-beta.1", "0.3.0-beta.2")).toBe("announce");
    expect(decide("0.3.0-beta.2", "0.3.0-beta.1")).toBe("record");
    expect(decide("0.3.0-beta.1", "0.3.0-beta.1")).toBe("none");
  });
  it("replaces a stored value it can't read, and does nothing for a running version it can't read", () => {
    expect(decide("garbage", "0.2.1")).toBe("record");
    expect(decide("0.2.1", "garbage")).toBe("none");
    expect(decide(null, "")).toBe("none");
  });
});

describe("releaseNotesUrl", () => {
  it("points at the release tag on GitHub", () => {
    expect(releaseNotesUrl("0.2.1")).toBe(
      "https://github.com/PuddleHQ/puddle/releases/tag/v0.2.1",
    );
  });
});
