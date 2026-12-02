# Branches and waves

Which branch a pull request targets, how a wave branch is kept current and lands, and how
protocol versions are numbered when several pull requests bump them at once. How a
candidate is built from a wave and how a release is tagged is in [release.md](release.md).

<a id="model"></a>
## The branches

- **`main`** is the latest released beta, plus hotfixes to it. Every commit on it is
  releasable, and release tags are only ever on `main`.
- **A wave branch**, `wave/<name>`, gathers the next beta (`wave/beta2`, then
  `wave/beta3`) or another body of work that must reach `main` in one piece. Feature and
  non-urgent fix pull requests target the open wave. The `waves` ruleset only lets a wave
  take pull requests.
- **A thread branch** is where one pull request is built. It is deleted when its pull
  request closes, merged or not. Work lands by merging its own pull request, never by
  closing it and carrying the commits over in another branch.

<a id="which-wave"></a>
## Which branch a pull request targets

| The pull request | Targets |
|---|---|
| A feature, a fix, docs or tests | The open wave |
| Bumps `PROTOCOL_VERSION` | The earliest open wave ([Protocol versions](#protocol)) |
| Exists to change CI, the review gate, the `xtask` commands, governance or the rules (its own subject is `.github/`, `xtask/`, `REVIEW.md`, `CLAUDE.md` or `docs/RULES.md`) | `main` |
| A hotfix the maintainer asks to land before the next beta ([Hotfixes](release.md#hotfix)) | `main` |
| Opened by Dependabot | The open beta wave, set by `target-branch` in `.github/dependabot.yml`; a security update opens against `main` |

A feature pull request that adds its own rule or CI step still goes to its wave: the
`governance` check judges it there, and again on the wave's pull request into `main`.

<a id="classes"></a>
What a pull request must say depends on its kind. A **fix** links the issue it closes and
ships a regression test ([R-TEST-001](../RULES.md#R-TEST-001)). A **feature** names the
user-facing doc it updated. A **risky change** (the protocol, the project file format, a
security boundary) says how an older client or an older project file behaves. While a
beta wave has candidates out, it takes fixes only ([Candidates](release.md#candidates)).

A stacked pull request keeps the one below it as its base; only the bottom of a stack
targets a wave. To move an open pull request, change its base on GitHub, merge the new
base in and push: changing the base alone runs no CI. Never close and reopen a pull
request to move it.

<a id="current"></a>
## Keeping a pull request current

A pull request merges its own base, never rebases: `git merge origin/wave/<name>` for a
pull request into a wave, `git merge origin/main` for one into `main`. If the merge
conflicts inside a `@generated` block, take either side and run `cargo xtask docs generate`.

<a id="churn"></a>
### Merging without churn

Every push runs CI again, and every push except a merge of the base into a head that
passed review starts a new review round. So:

- **Merge the base only when it is needed**: the pull request conflicts (GitHub then runs
  no CI on it), a protocol bump lost its number ([Protocol versions](#protocol)), or it
  needs code that has just landed. Not to look fresh while it waits.
- **One push per round.** Answer every finding, merge the base if needed, then push once.
  Don't push again while a round or CI runs on the head, unless it has failed.
- **A merge keeps a passed review.** When a passed pull request merges its base and its
  own diff doesn't change, `review-gate` carries the pass to the new head. A conflict
  resolution that changes the pull request's own lines, any other commit in the push, or
  a pull request that hadn't passed gets a normal round. A stacked pull request's pass
  carries the same way once the one below it lands and it merges the wave in, when its
  review named the base it was made against.
- **Draft until it is ready.** CI skips drafts.

<a id="owner"></a>
## The wave owner

The coordinator names one thread as the owner of each wave. The owner:

1. Creates the wave branch from `main`. A beta wave's first pull request bumps the
   workspace version to the beta it will ship as ([The version](release.md#version)).
2. Keeps the wave current with `main`. Since the wave only takes pull requests, the owner
   branches off the wave, merges `main` in, runs `cargo xtask docs strip` (it removes the
   `@doc` and `@section` blocks that `main` may still carry, which `docs check` refuses)
   and `cargo xtask docs generate`, and opens a **sync pull request** into the wave titled
   `chore(wave): merge main into wave/<name>`. Its auto-merge uses the **merge** method,
   never squash: a squashed sync leaves `main` out of the wave's history, and the same
   conflicts come back at the next sync. Sync after every hotfix and before landing.
3. Lands the wave ([Landing a wave](#landing)), and fixes what the wave's full CI finds
   with fix pull requests into the wave.

<a id="landing"></a>
## Landing a wave

A wave lands when it is feature-complete. The steps:

1. Sync the wave with `main`.
2. Open the pull request from the wave into `main`, titled `chore(wave): land
   wave/<name>`. List each pull request it carries, with its number and title. Copy in the
   "Governance change" section of every carried pull request that had one, and apply
   `governance-approved` if any did: `governance` diffs the whole wave against `main`.
   Turn on auto-merge (squash).
3. This pull request runs the full CI that pull requests into a wave skip: Windows,
   macOS, `doc`, `deny`, and after review the end-to-end jobs. The reviewer reviews the
   sync merges; the pull requests into the wave were reviewed already.
4. For a beta wave, testers' candidates are built from this pull request's green head,
   and fixes go into the wave until the testers' pass is clean
   ([Candidates](release.md#candidates)). During that phase the wave takes fixes only.
5. Once it lands, the release is tagged on `main` ([Cutting a release](release.md#cut)),
   the next wave is created from `main`, and the three `target-branch` lines in
   `.github/dependabot.yml` move to it. Dependabot needs the branch to exist, so create
   the next wave before the landing pull request merges.

Every pull request still open against a wave when it lands is moved to the next wave
first. The landed wave's branch is kept (the `waves` ruleset forbids deleting it), so a
pull request left on it targets a branch that will never land again.

<a id="protocol"></a>
## Protocol versions

Every pull request that bumps `PROTOCOL_VERSION` goes into the earliest open wave, so bumps
reach `main` in the order they land. Nobody hands out numbers: git serializes them.

1. **A bump takes the next number itself**: one more than its wave's when it is built. It
   sets `minor`, every doc and schema snapshot that names it, and adds the top line of the
   [protocol changelog](../../crates/jstream-protocol/CHANGELOG.md), `- **0.N**: ` followed
   by what this version changes for a client. The test
   `the_changelog_opens_on_the_current_version` holds that line to the number. It goes
   out of draft and turns on auto-merge like any other pull request.
2. **The first to land keeps the number.** Two bumps that took the same number added a
   line in the same place, so once one lands the other conflicts and GitHub won't merge
   it. Its thread merges the wave in, keeps the landed bump's line below its own, and
   takes the next number everywhere its change named the old one, all in one push.
3. **A conflicting bump comes first.** Its thread merges the wave in before anything else
   it is doing. The wave owner watches the wave's open bumps and tells a thread as soon
   as its bump conflicts.

If the wave lands first, an open bump moves to the next wave and takes the number after
the landed wave's.
