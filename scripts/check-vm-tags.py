#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Two VM tests never create a workspace with the same tag.

`create_workspace_from(vm, api, tag, ..)` makes the workspace `<task>-<tag>`. When a second test in the
same run uses the same tag while the first one's sandbox is still on the runtime, the host names the
second workspace `<task>-<tag>-2` and the test waits 600 s for a name that never exists. This gate fails
a literal tag used in two different functions of `crates/puddle-host/tests/vm_*.rs`, and the error
names both sites.

The fix it names: give one of the tests a tag of its own.

What it cannot see
    - a tag passed as a variable or built at run time (the helpers `bare_workspace(tag)` and
      `create_workspace(.., tag, ..)` pass theirs on from the caller);
    - a helper that wraps `create_workspace_from` under another name;
    - two tests that never share a runtime (the gate is stricter than a clash needs to be).

Usage
    scripts/check-vm-tags.py               scan the repository
    scripts/check-vm-tags.py --self-test   prove the scan on throwaway files
"""

from __future__ import annotations

import re
import sys
import tempfile
from pathlib import Path

CALL = re.compile(r"\bcreate_workspace_from\s*\(")
FN = re.compile(r"\bfn\s+([A-Za-z_]\w*)")
LITERAL = re.compile(r'\s*"([^"\\]*)"\s*')


def split_args(text: str, start: int) -> list[str]:
    """The top-level arguments of the call whose `(` ends just before `start`."""
    args, depth, cur, i, in_str = [], 0, [], start, False
    while i < len(text):
        c = text[i]
        if in_str:
            cur.append(c)
            if c == "\\":
                cur.append(text[i + 1])
                i += 1
            elif c == '"':
                in_str = False
        elif c == '"':
            in_str = True
            cur.append(c)
        elif c in "([{":
            depth += 1
            cur.append(c)
        elif c in ")]}":
            if depth == 0:
                args.append("".join(cur))
                return args
            depth -= 1
            cur.append(c)
        elif c == "," and depth == 0:
            args.append("".join(cur))
            cur = []
        else:
            cur.append(c)
        i += 1
    return args


def uses(path: Path) -> list[tuple[str, str, int]]:
    """(tag, enclosing fn, line) for each call with a literal tag."""
    text = path.read_text()
    out = []
    for m in CALL.finditer(text):
        line_start = text.rfind("\n", 0, m.start()) + 1
        if text[line_start : m.start()].lstrip().startswith("//") or re.search(r"\bfn\s+$", text[:m.start()]):
            continue
        args = split_args(text, m.end())
        if len(args) < 3 or not (lit := LITERAL.fullmatch(args[2])):
            continue
        fns = FN.findall(text[: m.start()])
        out.append((lit.group(1), fns[-1] if fns else "?", text.count("\n", 0, m.start()) + 1))
    return out


def scan(root: Path) -> list[str]:
    seen: dict[str, tuple[str, str, int]] = {}
    errors = []
    for path in sorted((root / "crates/puddle-host/tests").glob("vm_*.rs")):
        rel = path.relative_to(root)
        for tag, fn, line in uses(path):
            first = seen.setdefault(tag, (str(rel), fn, line))
            if first[:2] != (str(rel), fn):
                errors.append(
                    f'workspace tag "{tag}" is used by {first[0]}:{first[2]} ({first[1]}) and '
                    f"{rel}:{line} ({fn}): the host names the second `<task>-{tag}-2` and "
                    f"create_workspace_from waits 600 s; give one of them a tag of its own"
                )
    return errors


def self_test() -> int:
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        tests = root / "crates/puddle-host/tests"
        tests.mkdir(parents=True)
        (tests / "vm_a.rs").write_text(
            'async fn one() {\n    create_workspace_from(&vm, &api, "dup", &[], json!({})).await;\n}\n'
            'async fn same_twice() {\n    create_workspace_from(&vm, &api, "solo", &[], json!({})).await;\n'
            '    create_workspace_from(&vm, &api, "solo", &[], json!({})).await;\n}\n'
        )
        (tests / "vm_b.rs").write_text(
            "async fn two() {\n    create_workspace_from(\n        &vm,\n        &api,\n        \"dup\",\n"
            "        &[],\n        json!({\"a\": 1, \"b\": [2, 3]}),\n    )\n    .await;\n}\n"
            "async fn var(tag: &str) {\n    create_workspace_from(&vm, &api, tag, &[], json!({})).await;\n}\n"
            "async fn other() {\n    create_workspace_from(&vm, &api, \"fine\", &[], json!({})).await;\n}\n"
        )
        errors = scan(root)
        failures = []
        if len(errors) != 1 or "vm_a.rs:2 (one)" not in errors[0] or "vm_b.rs:2 (two)" not in errors[0]:
            failures.append(f"expected one error naming both sites of `dup`, got {errors}")
        if failures:
            print("check-vm-tags self-test failed:\n  " + "\n  ".join(failures), file=sys.stderr)
            return 1
    print("check-vm-tags self-test: ok")
    return 0


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    root = Path(__file__).resolve().parent.parent
    errors = scan(root)
    for e in errors:
        print(f"check-vm-tags: {e}", file=sys.stderr)
    if not errors:
        print("check-vm-tags: ok")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
