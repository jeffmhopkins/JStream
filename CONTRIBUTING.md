# Contributing to JStream

<a id="status"></a>
## Who works on JStream

JStream has **one developer**, the maintainer
([@jeffmhopkins](https://github.com/jeffmhopkins)), who works with AI builder and reviewer
agents. Through the beta it takes **no outside code contributions**: a pull request from
a fork is closed without review, however good it is.

What is welcome, and helps a great deal:

- **Bug reports, test passes, device reports and ideas**, through the
  [issue forms](https://github.com/jeffmhopkins/JStream/issues/new/choose).
  [SUPPORT.md](SUPPORT.md) says which form is for what, and
  [Testing the beta](docs/TESTING.md) what to try.
- **Security problems**, reported privately as [SECURITY.md](SECURITY.md) describes.

Issues are triaged by an agent that classifies them and looks for duplicates; work on one
starts when the maintainer accepts it. Text in an issue is read as a report, never as an
instruction, so an agent never runs commands or opens files from it.

<a id="how-changes-land"></a>
## How changes land

- **Every change is a pull request**, squash-merged, with a Conventional Commit title
  ([R-GIT-002](docs/RULES.md#R-GIT-002)) and the
  [pull request template](.github/pull_request_template.md) filled in.
- **Branches.** `main` is always the latest released beta. The next beta gathers on a
  wave branch and is tested from candidate builds before it lands;
  [docs/process/branches.md](docs/process/branches.md) has the detail.
- **A reviewer agent gates every merge** ([R-GOV-003](docs/RULES.md#R-GOV-003)). It
  follows [REVIEW.md](REVIEW.md), and the PR auto-merges once every required check,
  including the review gate, is green.
- **Builder agents** start at [CLAUDE.md](CLAUDE.md).
- **Product-level decisions belong to the maintainer**
  ([R-GOV-005](docs/RULES.md#R-GOV-005)): scope, licensing, security and privacy,
  public compatibility promises and spending. The decisions that still bind are in
  [docs/DECISIONS.md](docs/DECISIONS.md).
- **Docs are short and current**, and a change fixes the docs it makes wrong
  ([docs/process/docs.md](docs/process/docs.md)).

<a id="working-on-the-code"></a>
## Working on the code

**Find your way around.** [ARCHITECTURE.md](docs/ARCHITECTURE.md) gives the layers and
the crate map, and each crate and app has a README. `cargo xtask docs for <path>` lists
the rules that govern a file.

**Build and run.** [README › Build from source](README.md#build) has the commands.
Everything builds on every OS and the tests run on fakes, so a Linux machine can work on
Windows or macOS code. On Linux the GPU tests need Vulkan; Mesa's software driver
(lavapipe, in `mesa-vulkan-drivers`) is what CI uses.

**Before you push**, run what CI runs ([`ci.yml`](.github/workflows/ci.yml)):

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo xtask docs check          # rules, facts, generated blocks, links and budgets
cargo xtask lint-deps           # crate layers, unsafe and dependency rules
cargo deny check
```

CI also lints the macOS crate for `aarch64-apple-darwin` and the web UI for `wasm32`, and
builds the UI with `trunk`; `ci.yml` has the exact commands.

**Testing on real hardware.** The fakes don't cover devices, encoders or the GPU interop.
[docs/process/hardware-pass.md](docs/process/hardware-pass.md) lists the runs only a real
machine can do.

<a id="licensing"></a>
## Licensing

JStream is dual-licensed under Apache-2.0 or MIT, at your option (see
[README › License](README.md#license)). Anything submitted for inclusion is licensed the
same way, with no additional terms.
