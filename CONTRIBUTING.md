# Contributing to Puddle

Thanks for wanting to help. Puddle is a personal project of Tijs van Kampen, licensed
AGPL-3.0-or-later (see `LICENSE`). Send questions about contributing or the CLA to
<puddle@tijsvankampen.be>. Report security problems as [SECURITY.md](SECURITY.md) describes, not in
a public issue.

## Before your first pull request: the CLA

Every contributor signs the [Puddle Individual Contributor License Agreement](CLA.md) (CLA) once,
before their first contribution is merged. It is the Harmony Individual CLA (HA-CLA-I 1.0) with its
placeholders filled in.

In short, with the [CLA](CLA.md) text as what counts:

- **You keep the copyright** in your contribution and can use it however you like (§2.1(a)).
- You give the project owner a broad, irrevocable, transferable licence to your contribution,
  including a patent licence (§2.1(b), §2.2).
- **The owner may relicense** your contribution under any licence, including permissive or
  proprietary ones, but must always also offer it under the licence Puddle used when you submitted
  it (§2.3, Harmony "Option Five"). This allows, for example, moving Puddle under an organisation
  later. Your contribution stays available under AGPL-3.0-or-later either way.
- You confirm the work is yours to give (§3). **If you write code as an employee**, your employer
  may own it: get your employer's approval first (§3(c)), or ask us about the entity version.

### Signing the CLA

1. Read [CLA.md](CLA.md) (version 1.0).
2. Open your pull request.
3. Post this comment on the pull request, from the GitHub account that made the commits:

   > I have read the Puddle CLA (version 1.0) and I hereby sign it.

That comment is your electronic signature. You sign once per CLA version, not per pull request. If
the CLA's version changes, you are asked to sign the new version on your next pull request.

## Work you did not write

Only submit work you wrote yourself. If a change includes code, text or images written by someone
else, such as code copied from another project or generated from a template:

- put it in a separate commit, not mixed with your own work;
- say in the pull request where it comes from and under which licence, with a link;
- mark it in the pull request description as "Submitted on behalf of a third party: <name>".

Material under a licence that isn't compatible with AGPL-3.0-or-later can't be accepted.

## Pull requests

- Branch from `develop` and open the pull request against `develop`. `main` holds released
  versions only.
- Keep a pull request to one change, with a description of what and why.
- Run `scripts/check.sh` before pushing, or enable the hooks with `git config core.hooksPath .githooks`.
  The rules your change must meet are in [docs/STANDARDS.md](docs/STANDARDS.md).
- To find your way around the code, read the architecture pages in
  [docs/architecture/](docs/architecture/README.md), starting with the building block view and the glossary.
- By submitting a pull request you confirm that your contribution falls under the CLA you signed.
- Keep code, comments, docs and commit messages self-contained. Say the reason in words or cite an ADR or
  spec section, and don't reference ticket or planning-note IDs. The `standalone` gate and the
  `commit-msg` hook check this.
- Write the name as "Puddle" in prose, UI text and comments. The lowercase `puddle` is for the command,
  crates, packages, paths and other identifiers. The `standalone` gate (`scripts/check-product-name.sh`)
  flags a lowercase `puddle` that reads as prose.

### Maintainer note: branch protection

`develop` takes changes only through pull requests whose four checks pass, and squashes each into one
commit that takes the pull request's title and description. The checks are
`linux (all gates)`, `windows-msvc (build, clippy, tests)`, `vm-linux (KVM, msb microVMs)` and
`vm-windows (WHP, msb microVMs)`. A pull request need not be up to date with `develop`, and no
approving review is required while there is one maintainer. Force-push and deletion are blocked.
`main` takes pull requests from `develop` as merge commits, with the same four checks. Force-push and
deletion are blocked there too, and `v*` tags can't be deleted or moved. When outside contributors
join, require an approving review on `develop` and `main`.

## Licence headers

Every source file starts with an SPDX licence identifier in the file's own comment syntax, as its
first line (after a shebang, if any):

```rust
// SPDX-License-Identifier: AGPL-3.0-or-later
```

```sh
# SPDX-License-Identifier: AGPL-3.0-or-later
```

```html
<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
```

Package manifests carry the same identifier (`license = "AGPL-3.0-or-later"` in `Cargo.toml`,
`"license": "AGPL-3.0-or-later"` in `package.json`). Files that come from elsewhere keep their own
identifier and copyright line (see "Work you did not write"). Generated files and lock files need
no header. `scripts/check-spdx.sh` checks that the identifier is the licence of the file's crate (from
`cargo metadata`), or the workspace licence outside every crate. Files under `vendor/` and
`ci/msb-repros/` keep their own.
