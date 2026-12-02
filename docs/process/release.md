# Releasing

How a JStream version is numbered, how testers get candidate builds of the next beta, and
how a tag becomes a downloadable release. What a user does with the download is in
[Getting started](../GETTING-STARTED.md); what a tester does is in
[TESTING.md](../TESTING.md). Which branch work lands on is in [branches.md](branches.md).

<a id="version"></a>
## The version

The release version is `[workspace.package] version` in the root `Cargo.toml`, following
[SemVer](https://semver.org/spec/v2.0.0.html). The shipped apps take it with
`version.workspace = true`: `jstream-desktop`, `jstream-daemon`, `jstream-cli`,
`jstream-vcam-windows`, `jstream-browser-helper` and `jstream-ui`, whose About dialog shows
it with the commit. It is what `--version` prints and what logs and crash reports name.
The macOS bundle version is its numbers without the pre-release part, as Apple's keys
allow (`scripts/mac/bundle-app.sh`). Libraries stay at `0.0.0`.

Until the first stable release the version is `0.1.0-beta.N`. A beta wave's first pull
request bumps it to the beta the wave will ship as (`chore: release 0.1.0-beta.2`), with
`Cargo.lock` updated by `cargo update -w`. A hotfix to a released beta is
`0.1.0-beta.N.M`, which sorts after `beta.N` and before `beta.N+1`.

<a id="candidates"></a>
## Candidates

Testers never test a release before it exists, and never test a build that skipped CI.
They test **candidates**: builds of the beta wave's pull request into `main`.

1. **When.** The wave is feature-complete and its landing pull request is open, out of
   draft, with `main` merged in ([Landing a wave](branches.md#landing)). Its head has
   passed every pull-request workflow, `review-gate`, and the `after-review` run that
   `review-gate` dispatches once review passes (Windows, macOS, the end-to-end jobs).
2. **Cut it.** On GitHub, **Actions** › **release** › **Run workflow**, on the wave
   branch, with **candidate** ticked (an agent can start the same run through the API).
   The `ui` job refuses the run unless all of step 1 holds for that exact commit.
3. **What it publishes.** The same packages a release would, as a pre-release that is
   never GitHub's "latest", under a tag that is not a version: `candidate-`, the
   version's pre-release part, and the next free number, as in `candidate-beta.2-1`. The
   build calls itself the version it will ship as. The in-app update check skips tags it
   cannot read as a version, so no installed copy is offered a candidate. Never use a
   version-style tag such as `v0.1.0-beta.2-rc.1`: the update check and the `.deb` version
   both sort it above the final `v0.1.0-beta.2`.
4. **Test it.** Testers file the test-pass forms against the candidate, and the
   maintainer runs the [hardware pass](hardware-pass.md). Fixes go into the wave, the
   landing pull request runs the full CI again, and a new candidate is cut, until the
   pass is clean.

<a id="audit"></a>
## The docs audit

Before a wave lands, every doc is re-read against the code, one area per agent, and what
is wrong is fixed in pull requests into the wave
([docs.md › The audit](docs.md#audit)).

<a id="notes"></a>
## Release notes

Every pull request description has a `## Release note` line: one sentence a user would
want to read, or "none". A wave lands as one squash, so GitHub's generated list on the
release names only the landing pull request. Before landing, the wave owner collects the
release-note lines of every pull request merged into the wave, drops the "none"s, groups
the rest under a few headings, and puts them in the landing pull request's description.
Once the release is published, they go at the top of its text on GitHub.

<a id="cut"></a>
## Cutting a release

Only the maintainer, or an agent the maintainer asked, releases.

1. **Land the wave.** The landing pull request merges into `main` once the candidates'
   pass is clean. Its tree is the tree of the candidate that passed: both share the
   version, and `main` was merged in before the candidate was built. Check that
   `git diff <candidate tag> main` is empty.
2. **Tag it**, one of two ways:
   - From a clone: `git tag -a v<version> <commit> -m "JStream <version>"`, then
     `git push origin v<version>`.
   - Without git: **Actions** › **release** › **Run workflow** on `main`, candidate
     unticked. The run takes `v` and `main`'s version as its tag, and `publish` creates it
     on the commit it built.
3. **The workflow** (`.github/workflows/release.yml`; its header comment and job comments
   are the full description) runs on the tag:
   - `ui` fails unless the tag is `v` and the version every shipped app has, and the
     commit is on `main`. A dispatched run stops if that tag already exists. Then it
     builds the web UI with the same pinned tools as `after-review`.
   - `zip`, `linux` and `macos` build each platform's packages from a clean build:
     `jstream-v<version>-windows-x64.zip`, `jstream-v<version>-linux-amd64.deb`,
     `jstream-v<version>-linux-x86_64.AppImage` and `jstream-v<version>-macos-arm64.dmg`,
     each with its SHA-256 and its part of the notes. `streamdeck` packs the
     [Stream Deck plugin](../../integrations/streamdeck/README.md).
   - `publish`, the only job allowed to write to the repository, waits for all of them
     and creates the release with every package and checksum. If any job fails, nothing
     is published. A version with a pre-release part is marked as a pre-release.
4. **Check the release page**: each package downloads and its checksum matches; the zip
   starts on a clean Windows machine, the `.dmg` on a Mac once allowed in Privacy &
   Security, the `.deb` and AppImage on a Linux desktop, and the Stream Deck plugin
   installs by double-click and pairs. The pitch still matches the product: the README's
opening, the repository description, and the one-line descriptions the packages carry.
Add the [release notes](#notes).
5. **Open the next wave** if it isn't open yet, and move Dependabot to it
   ([Landing a wave](branches.md#landing)).

<a id="hotfix"></a>
## Hotfixes

A fix that can't wait for the next beta, including a security fix (security fixes go to
the latest beta only), is a pull request straight into `main` that also bumps the version
to `0.1.0-beta.N.M`. Once it lands, tag it as in [Cutting a release](#cut), and the
wave owner merges `main` into the open wave ([The wave owner](branches.md#owner)).
Until [issue 2110](https://github.com/jeffmhopkins/JStream/issues/2110) is fixed, a
hotfix release fails at the `streamdeck` job: the Stream Deck plugin's version mapping
cannot express `beta.N.M`, and `publish` waits for every job.
Dependabot's security updates open against `main` for the same reason.

<a id="signing"></a>
## Signing

Windows builds are unsigned until a code-signing certificate is available; the notes and
the guide say how to get past SmartScreen. When one is, signing joins the `zip` job before
the zip is written, and the browser helper's exe and DLL get the same certificate. The
macOS image stays unsigned for good ([ROADMAP](../../ROADMAP.md)), and the Linux packages
are unsigned.

<a id="bad"></a>
## A bad release

Mark it as a pre-release or delete it on GitHub, fix it with a hotfix, and tag the new
version. A tag is never moved to another commit.
