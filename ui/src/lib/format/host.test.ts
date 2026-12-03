// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { guessRegistrable, hostParts } from "./host.ts";

describe("hostParts", () => {
  it("bolds the registrable domain and keeps the labels before it apart", () => {
    expect(hostParts("api.stripe.com", { port: 443 })).toEqual({
      wildcard: false,
      lead: "api.",
      main: "stripe.com",
      port: 443,
      usualPort: true,
    });
  });

  it("marks a wildcard and reads a port written in the value", () => {
    expect(hostParts("*.github.com:8443")).toEqual({
      wildcard: true,
      lead: "",
      main: "github.com",
      port: 8443,
      usualPort: false,
    });
  });

  it("trusts the registrable domain the service gave", () => {
    expect(
      hostParts("a.b.example.org", { registrable: "b.example.org" }),
    ).toMatchObject({
      lead: "a.",
      main: "b.example.org",
    });
  });

  it("keeps an IP literal whole and shows no port for an SRV lookup", () => {
    expect(hostParts("10.0.0.5", { port: 0 })).toMatchObject({
      lead: "",
      main: "10.0.0.5",
      port: null,
    });
  });

  it("guesses three labels under a country second level", () => {
    expect(guessRegistrable("www.example.co.uk")).toBe("example.co.uk");
    expect(guessRegistrable("www.example.com")).toBe("example.com");
    expect(guessRegistrable("localhost")).toBe("localhost");
  });

  it("returns a short name and an IP literal unchanged", () => {
    expect(guessRegistrable("example.com")).toBe("example.com");
    expect(guessRegistrable("10.0.0.5")).toBe("10.0.0.5");
  });

  it("drops a leading dot and lets an explicit port win over a written one", () => {
    expect(hostParts(".example.com:80", { port: 443 })).toMatchObject({
      wildcard: false,
      main: "example.com",
      port: 443,
      usualPort: true,
    });
  });

  it("keeps the host whole when the given registrable domain is not its suffix", () => {
    expect(
      hostParts("a.example.com", { registrable: "other.org" }),
    ).toMatchObject({
      lead: "",
      main: "a.example.com",
      port: null,
    });
  });

  it("guesses three labels under the other common second levels", () => {
    expect(guessRegistrable("www.foo.or.jp")).toBe("foo.or.jp");
    expect(guessRegistrable("www.foo.ne.jp")).toBe("foo.ne.jp");
    expect(guessRegistrable("www.foo.go.jp")).toBe("foo.go.jp");
    expect(guessRegistrable("www.foo.gob.mx")).toBe("foo.gob.mx");
    expect(guessRegistrable("www.foo.nom.es")).toBe("foo.nom.es");
    expect(guessRegistrable("www.foo.ltd.uk")).toBe("foo.ltd.uk");
  });

  it("splits a host written with a trailing dot like the one without", () => {
    expect(hostParts("a.b.example.com.")).toMatchObject({
      lead: "a.b.",
      main: "example.com",
    });
    expect(hostParts("example.com.:8443")).toMatchObject({
      lead: "",
      main: "example.com",
      port: 8443,
    });
  });

  it("reads the port of a bracketed IPv6 literal and keeps the address whole", () => {
    expect(hostParts("[::1]:443")).toEqual({
      wildcard: false,
      lead: "",
      main: "[::1]",
      port: 443,
      usualPort: true,
    });
    expect(hostParts("[2001:db8::1]")).toMatchObject({
      main: "[2001:db8::1]",
      port: null,
    });
  });
});
