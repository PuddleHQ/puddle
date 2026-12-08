// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import {
  insideTracingCall,
  judge,
  skippedVmTests,
  type AddedLine,
} from "./diff-coverage.ts";

const rust = [
  "fn reconcile() {", // 1
  "    let n = count();", // 2
  "    tracing::info!(", // 3
  "        stopped = n,", // 4
  '        kept = format!("{}", (n + 1)),', // 5
  '        "reconciled"', // 6
  "    );", // 7
  "    let after = never_run();", // 8
  '    warn!("one line");', // 9
  "}", // 10
];

describe("insideTracingCall", () => {
  it("is true for the field, message and closing lines of a multi-line call", () => {
    for (const n of [4, 5, 6, 7]) expect(insideTracingCall(rust, n)).toBe(true);
  });
  it("is false for the opener, the statements around it and a one-line call", () => {
    for (const n of [2, 3, 8, 9])
      expect(insideTracingCall(rust, n)).toBe(false);
  });
  it("is false for the arguments of a call that is not a tracing macro", () => {
    const f = ["    compute(", "        value,", "    );"];
    expect(insideTracingCall(f, 2)).toBe(false);
  });
  it("is false for a line after a finished statement, whatever opened above it", () => {
    const f = ["    info!(", '        "a"', "    );", "    x = 1;", "    y,"];
    expect(insideTracingCall(f, 5)).toBe(false);
  });
});

describe("judge with a tracing call", () => {
  const lines = (...n: number[]) =>
    n.map((line): AddedLine => ({ path: "src/r.rs", line, text: "x" }));
  const cov = new Map([
    [
      "src/r.rs",
      new Map([
        [3, 1],
        [4, 0],
        [5, 0],
        [8, 0],
      ]),
    ],
  ]);
  it("does not fail the fields of a call but still fails a plain unrun line", () => {
    const r = judge(lines(3, 4, 5, 8), cov, [], () => rust);
    expect(r.uncovered.map((u) => u.line)).toEqual([8]);
  });
  it("fails the opener when the event never fires", () => {
    const zero = new Map([
      [
        "src/r.rs",
        new Map([
          [3, 0],
          [4, 0],
        ]),
      ],
    ]);
    const r = judge(lines(3, 4), zero, [], () => rust);
    expect(r.uncovered.map((u) => u.line)).toEqual([3]);
  });
});

describe("skippedVmTests", () => {
  const at = (path: string, text: string, line = 1): AddedLine => ({
    path,
    line,
    text,
  });
  const body = (name: string) => ["#[test]", `fn ${name}() {}`];
  it("flags a test in a src module under a vm_ folder or file", () => {
    for (const p of [
      "crates/a/src/vm_support/tests.rs",
      "crates/a/src/vm_kit.rs",
      "crates/a/src/x/vm_y/mod.rs",
    ]) {
      expect(
        skippedVmTests([at(p, "#[test]")], () => body("the_key_is_fixed")),
      ).toHaveLength(1);
    }
  });
  it("flags tokio and rstest attributes too", () => {
    const p = "crates/a/src/vm_support/t.rs";
    for (const t of [
      "#[tokio::test]",
      '#[tokio::test(flavor = "x")]',
      "#[rstest]",
    ]) {
      expect(skippedVmTests([at(p, t)], () => ["x", "fn a() {}"])).toHaveLength(
        1,
      );
    }
  });
  it("passes a test named vm_*, a tests/vm_ binary, a plain module and non-test lines", () => {
    const p = "crates/a/src/vm_support/tests.rs";
    expect(skippedVmTests([at(p, "#[test]")], () => body("vm_boots"))).toEqual(
      [],
    );
    expect(
      skippedVmTests([at("crates/a/tests/vm_x.rs", "#[test]")], () =>
        body("a"),
      ),
    ).toEqual([]);
    expect(
      skippedVmTests([at("crates/a/src/support/tests.rs", "#[test]")], () =>
        body("a"),
      ),
    ).toEqual([]);
    expect(skippedVmTests([at(p, "fn helper() {}")], () => body("a"))).toEqual(
      [],
    );
    expect(
      skippedVmTests([at("src/vm_a.ts", "#[test]")], () => body("a")),
    ).toEqual([]);
  });
  it("flags a test whose fn is not found within a few lines (it cannot be shown to be a vm_ test)", () => {
    const p = "crates/a/src/vm_support/t.rs";
    expect(
      skippedVmTests([at(p, "#[test]")], () => ["x", "// no fn here"]),
    ).toHaveLength(1);
    expect(skippedVmTests([at(p, "#[test]")], () => undefined)).toHaveLength(1);
  });
});
