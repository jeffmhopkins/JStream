# How the docs work

JStream's docs are a short map of the current state. They say what the product is, how it
is shaped and how to work on it. What the code does in detail is rustdoc beside the code,
or is generated from the code.

<a id="set"></a>
## The doc set

| Reader | Reads |
|---|---|
| A user | `README.md`, `docs/GETTING-STARTED.md` |
| Anyone changing code | `CLAUDE.md`, `docs/ARCHITECTURE.md`, `docs/RULES.md`, the README of the crate |
| The reviewer agent | `REVIEW.md` |
| Anyone asking why | `docs/DECISIONS.md` |
| The maintainer, and release work | `docs/process/`: this page, [branches](branches.md), [releasing](release.md), [triage](triage.md), the [hardware pass](hardware-pass.md) and the [agent's pre-pass](agent-pre-pass.md) |

A doc has no metadata block, no history and no decision-record or pull request numbers
([R-DOC-005](../RULES.md#R-DOC-005)). A heading can be linked by the anchor GitHub gives
it, or by an `<a id="…"></a>` line above it where the link must survive a reworded
heading.

<a id="accuracy"></a>
## What keeps a doc accurate

1. A change that makes a doc wrong fixes it in the same pull request, and the reviewer
   blocks one that doesn't ([R-DOC-004](../RULES.md#R-DOC-004)).
2. Detail that a code change would invalidate is rustdoc or generated
   ([R-DOC-015](../RULES.md#R-DOC-015), [R-DOC-006](../RULES.md#R-DOC-006)).
3. Docs are kept short enough to re-read ([R-DOC-013](../RULES.md#R-DOC-013)).
4. The audit below.

<a id="audit"></a>
## The audit before a release

Before each release, every doc is re-read against the code, area by area, and what is
wrong is fixed in a pull request. Facts marked `check = "manual"` in `docs/facts.toml`
are re-read against their `source.url` in the same pass.

<a id="check"></a>
## What `cargo xtask docs check` checks

It reads every Markdown file git tracks, except those under `.github/` and the licences.

| Check | Fails the check |
|---|---|
| Rule metadata ([below](#rules)) | yes |
| Facts ([below](#facts)) | yes |
| A `@generated` block that differs from its source ([below](#generated)) | yes |
| A git conflict marker, a duplicate `<a id>`, a leftover `@doc` or `@section` block | yes |
| A link to a file or anchor in the repository that does not resolve | warns |
| A doc over its line budget, or a line over 120 characters outside tables, code and links | warns |
| A history marker: `ADR-` and digits, or an issue or pull request number in parentheses | warns |

The last three only warn while the docs are rewritten to fit them. The summary line counts
them, and `cargo xtask docs check --all` lists them. The decision records under
`docs/adr/` are left out of those three, and `docs/DECISIONS.md` may name records.

The budgets are the `BUDGETS` table in `xtask/src/docs/check.rs`. The generated pages in
`docs/reference/` have a cap there too, and no history check.

`cargo xtask docs strip` removes `@doc` and `@section` blocks, for a merge that brings
them back from a branch that still has them.

`cargo xtask docs for <path>` lists the rules whose `applies_to` match a path, and the
README of the crate that owns it.

<a id="rules"></a>
## Rules format

```markdown
<a id="R-RT-001"></a>
### R-RT-001: Audio thread does not allocate or block
<!-- @rule
status = "active"                                  # active | retired
enforced_by = ["test:jstream_audio::rt::no_alloc", "review"]
applies_to = ["crates/jstream-audio/src/rt/**"]
-->
```

A rule's ID is permanent. A rule that no longer applies is marked `retired` and keeps
its entry. `applies_to` globs must be valid but may match nothing yet. The check verifies
every `enforced_by` entry:

| Entry | Meaning | Checked how |
|---|---|---|
| `ci:<check>` | A CI check | It is in [the check list](../RULES.md#R-GIT-003) |
| `lint:<lint>` | A lint | It is set above `allow` in the root `Cargo.toml`: `<tool>::<name>` under `[workspace.lints.<tool>]`, a bare name under `[workspace.lints.rust]` |
| `deny:<section>` | A cargo-deny policy | `deny.toml` has a top-level `[<section>]` table |
| `test:<path>` | A test, or a module of tests | The path starts with a crate (`-` written `_`) or an integration test target and names a test in it, read from the source without building |
| `review` | Judged by the reviewer agent ([REVIEW.md](../../REVIEW.md)) | not checked |
| `human` | Needs the maintainer's judgment | not checked |

<a id="facts"></a>
## Facts

A value that appears in more than one place, or comes from outside the repo (a minimum
OS build, the toolchain version), is registered once in `docs/facts.toml`. In prose it is
written right before its marker, `build 22000<!--fact:min-windows-build-->`, and the check
fails when the two differ. A fact with `check = "file"` is also compared with the file
and key it names.

<a id="generated"></a>
## Generated content

A block between `<!-- @generated begin <name> -->` and `<!-- @generated end <name> -->`
is written by `cargo xtask docs generate` and never by hand. The check fails when a block
differs from what the generator would write.

| Block | In | From |
|---|---|---|
| `adr-status` | each decision record | its `status` |
| `adr-index` | `docs/adr/README.md` | every record's metadata |
| `reference` | each page in `docs/reference/` | the protocol and MCP schema snapshots, the apps' `USAGE` help, the crates' `Cargo.toml` |
| `crate-map` | `docs/ARCHITECTURE.md` | the same rows as the crates page, with each crate's `unsafe_allowed` |

<a id="governance"></a>
## Governance: protecting the checks

An agent could pass the gate by weakening it. These are **governance changes**, and the
`governance` check fails on them unless the pull request carries the label
`governance-approved` **and** its description has a non-empty "Governance change" section
saying what is loosened or tightened, and why ([R-GOV-001](../RULES.md#R-GOV-001)):

- an edit to a rule's `applies_to`, `enforced_by` or `status`; deleting a rule; making a
  retired rule active again;
- an edit to `deny.toml`, `clippy.toml`, `rustfmt.toml`, `rust-toolchain.toml`,
  `[workspace.lints]` or the root manifest's `[lints]`, `.github/**`, `REVIEW.md`, this
  file, `xtask/src/main.rs`, `xtask/src/governance.rs`, `xtask/src/lint_deps.rs` (which
  holds the `unsafe` and native-code allowlists) or `xtask/src/docs/**` (which holds the
  doc budgets);
- adding or editing a package manifest whose `[lints]` is not exactly
  `workspace = true`, including a new crate with no `[lints]` table;
- a new `#[allow(…)]` or `#[expect(…)]` attribute, also inside `#[cfg_attr(…)]`. It must
  carry `reason = "…"` too.

A Dependabot pull request that only re-pins `uses:` references to full commit SHAs is
approved in advance and needs no label. Agents and the maintainer may both apply the
label, and the weekly sweep lists every pull request merged with it for the maintainer
to audit ([R-GOV-002](../RULES.md#R-GOV-002)).

`cargo xtask governance --base <rev>` lists the governance changes between `HEAD` and its
merge base with `<rev>`. The `governance` workflow builds that checker from the pull
request's **base** commit and runs it on the head, so a pull request's edits to the
checker never change how its own check runs. The workflow file is the exception: GitHub
runs the pull request's own version of it, so only review and the weekly audit stand
behind an edit that disables it.

<a id="dependency-lint"></a>
## Dependency lint

`cargo xtask lint-deps` checks the rules whose `enforced_by` names `ci:lint-deps`: crate
metadata, layering, which crates may use `unsafe`, native code and workspace-managed
versions. What it checks exactly is in the module docs of `xtask/src/lint_deps.rs`.
