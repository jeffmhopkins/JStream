//! `cargo xtask governance --base <rev> [--event <path>]` (docs/process/docs.md#governance).
//!
//! Lists the governance changes between the merge base of `<rev>` and `HEAD` (that is,
//! `git diff <rev>...HEAD`): edits to lint, dependency and CI configuration, to the
//! checkers, to the reviewer's brief and the docs process page, to a rule's metadata, and
//! new lint suppressions.
//! Given a `pull_request` event payload (`--event`, or `GITHUB_EVENT_PATH` in Actions), it
//! fails unless the PR carries the `governance-approved` label and a non-empty "Governance
//! change" section (R-GOV-001), or is a Dependabot PR that only changes pinned `uses:`
//! references. Without a payload it only lists.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::docs::is_tracked;
use crate::docs::parse::{Rule, parse};

/// The label that approves governance changes.
const LABEL: &str = "governance-approved";
/// The PR description section that justifies them.
const SECTION: &str = "Governance change";
/// The author of Dependabot PRs.
const DEPENDABOT: &str = "dependabot[bot]";

/// Files whose every edit is a governance change.
const PROTECTED_FILES: &[&str] = &[
    "deny.toml",
    "clippy.toml",
    "rustfmt.toml",
    "rust-toolchain.toml",
    "docs/process/docs.md",
    "REVIEW.md",
    "xtask/src/main.rs",
    "xtask/src/governance.rs",
    "xtask/src/lint_deps.rs",
];
/// Directories whose every edit is a governance change.
const PROTECTED_DIRS: &[&str] = &[".github/", "xtask/src/docs/"];

/// The keys of a rule's `@rule` block whose edits are governance changes.
const KEYS: &[&str] = &["applies_to", "enforced_by", "status"];

/// One changed file: its contents at the merge base and at `HEAD` (`None`: absent).
#[derive(Debug)]
struct FileChange {
    path: String,
    base: Option<String>,
    head: Option<String>,
}

/// One governance change, as printed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    path: String,
    what: String,
}

/// The pull request, from the event payload.
#[derive(Debug, Default)]
struct Pr {
    labels: Vec<String>,
    body: String,
    author: String,
}

/// The outcome for a pull request.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Pass(String),
    Fail(Vec<String>),
}

fn push(out: &mut Vec<Change>, path: &str, what: String) {
    out.push(Change {
        path: path.to_owned(),
        what,
    });
}

/// Classifies every changed file. Pure: the git layer only gathers `files`.
fn classify(files: &[FileChange]) -> Vec<Change> {
    let mut out = Vec::new();
    for f in files {
        let p = f.path.as_str();
        if PROTECTED_FILES.contains(&p) || PROTECTED_DIRS.iter().any(|d| p.starts_with(d)) {
            let verb = match (&f.base, &f.head) {
                (None, _) => "adds",
                (_, None) => "deletes",
                _ => "edits",
            };
            push(&mut out, p, format!("{verb} a protected file"));
        }
        if p == "Cargo.toml" || p.ends_with("/Cargo.toml") {
            lints(f, &mut out);
        }
        if is_tracked(p) {
            rule_meta(f, &mut out);
        }
        if p.ends_with(".rs")
            && let Some(head) = &f.head
        {
            new_suppressions(p, f.base.as_deref(), head, &mut out);
        }
    }
    out
}

/// The value at `path` in a TOML table.
fn lookup<'t>(t: Option<&'t toml::Table>, path: &[&str]) -> Option<&'t toml::Value> {
    let (first, rest) = path.split_first()?;
    let mut v = t?.get(*first)?;
    for k in rest {
        v = v.get(k)?;
    }
    Some(v)
}

/// `[workspace.lints]` and root `[lints]` edits, and package manifests (any non-root
/// `Cargo.toml`, added or edited) whose `[lints]` is not exactly `workspace = true`: a
/// crate's own table, or none at all, loosens the workspace lints for that crate.
fn lints(f: &FileChange, out: &mut Vec<Change>) {
    let Some(head) = &f.head else {
        return; // a deleted crate takes its lints with it
    };
    let table = |s: &str| s.parse::<toml::Table>().ok();
    let (b, h) = (f.base.as_deref().and_then(table), table(head));
    if lookup(b.as_ref(), &["workspace", "lints"]) != lookup(h.as_ref(), &["workspace", "lints"]) {
        push(out, &f.path, "edits `[workspace.lints]`".into());
    }
    let new = lookup(h.as_ref(), &["lints"]);
    let inherits = new
        .and_then(toml::Value::as_table)
        .is_some_and(|t| t.len() == 1 && t.get("workspace") == Some(&toml::Value::Boolean(true)));
    if inherits {
        return;
    }
    if f.path != "Cargo.toml" {
        let verb = if f.base.is_none() { "adds" } else { "edits" };
        push(
            out,
            &f.path,
            format!("{verb} a package manifest whose `[lints]` is not exactly `workspace = true`"),
        );
    } else if lookup(b.as_ref(), &["lints"]) != new {
        push(out, &f.path, "edits the root `[lints]` table".into());
    }
}

/// A metadata value for messages.
fn show(v: Option<&toml::Value>) -> String {
    v.map_or_else(|| "(none)".to_owned(), ToString::to_string)
}

/// Edits of `KEYS` between two metadata blocks, as "`key`: old → new".
fn key_edits(base: Option<&toml::Table>, head: Option<&toml::Table>) -> Vec<String> {
    KEYS.iter()
        .filter_map(|k| {
            let (b, h) = (base.and_then(|t| t.get(*k)), head.and_then(|t| t.get(*k)));
            (b != h).then(|| format!("`{k}`: {} → {}", show(b), show(h)))
        })
        .collect()
}

/// Governance-relevant changes to the rules in a doc: a deleted rule, an edit to one of
/// `KEYS`, and a retired rule made active again (a retired ID is never reused).
fn rule_meta(f: &FileChange, out: &mut Vec<Change>) {
    let Some(base_text) = &f.base else {
        return; // a new doc edits no existing rule
    };
    let p = f.path.as_str();
    let base = parse(p, base_text, &mut Vec::new());
    let head = parse(p, f.head.as_deref().unwrap_or_default(), &mut Vec::new());
    let status = |r: &Rule| {
        r.meta
            .as_ref()
            .and_then(|m| m.get("status"))
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
    };
    for r in &base.rules {
        let Some(h) = head.rules.iter().find(|h| h.id == r.id) else {
            push(out, p, format!("rule `{}` deleted", r.id));
            continue;
        };
        for e in key_edits(r.meta.as_ref(), h.meta.as_ref()) {
            push(out, p, format!("rule `{}` {e}", r.id));
        }
        if status(r).as_deref() == Some("retired") && status(h).as_deref() != Some("retired") {
            push(out, p, format!("rule `{}` reuses a retired id", r.id));
        }
    }
}

/// Length of the attribute at the start of `s` through its closing `]`, skipping string
/// literals. Also used by lint-deps to read a crate root's leading inner attributes.
pub(crate) fn attr_len(s: &str) -> Option<usize> {
    let (mut depth, mut in_str, mut escaped) = (0usize, false, false);
    for (k, c) in s.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '[' => depth += 1,
            ']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(k + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits `s` at its top-level commas (outside brackets and string literals).
fn split_top(s: &str) -> Vec<&str> {
    let (mut parts, mut start) = (Vec::new(), 0);
    let (mut depth, mut in_str, mut escaped) = (0usize, false, false);
    for (k, c) in s.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&s[start..k]);
                start = k + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

/// Whether an attribute's contents (between `[` and `]`) suppress lints: `allow(…)` or
/// `expect(…)`, directly or among the attributes of a `cfg_attr(<predicate>, …)`, which
/// may nest.
fn suppresses(meta: &str) -> bool {
    let m = meta.trim_start();
    if let Some(args) = m.strip_prefix("allow").or_else(|| m.strip_prefix("expect")) {
        return args.trim_start().starts_with('(');
    }
    let Some(args) = m
        .strip_prefix("cfg_attr")
        .map(str::trim_start)
        .and_then(|a| a.strip_prefix('('))
        .and_then(|a| a.trim_end().strip_suffix(')'))
    else {
        return false;
    };
    split_top(args).into_iter().skip(1).any(suppresses)
}

/// `#[allow(…)]` / `#[expect(…)]` attributes (outer or inner, also inside `cfg_attr`) in
/// Rust source, with whitespace collapsed, and their 1-based line. `//` comment lines are
/// skipped. This is a text scan: attribute text inside string literals counts too.
fn suppressions(src: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut offset = 0;
    for (i, line) in src.split_inclusive('\n').enumerate() {
        let start = offset;
        offset += line.len();
        if line.trim_start().starts_with("//") {
            continue;
        }
        for (j, _) in line.match_indices('#') {
            let at = start + j;
            let bang = usize::from(src[at + 1..].starts_with('!'));
            if !src[at + 1 + bang..].starts_with('[') {
                continue;
            }
            let Some(len) = attr_len(&src[at..]) else {
                continue;
            };
            // `#`, an optional `!`, then `[` … `]`.
            if suppresses(&src[at + 2 + bang..at + len - 1]) {
                let attr = src[at..at + len].split_whitespace().collect::<Vec<_>>();
                out.push((attr.join(" "), i + 1));
            }
        }
    }
    out
}

/// Suppression attributes in `head` that `base` doesn't have (compared as a multiset).
fn new_suppressions(p: &str, base: Option<&str>, head: &str, out: &mut Vec<Change>) {
    let mut old: BTreeMap<String, usize> = BTreeMap::new();
    for (a, _) in suppressions(base.unwrap_or_default()) {
        *old.entry(a).or_default() += 1;
    }
    for (a, line) in suppressions(head) {
        if let Some(n) = old.get_mut(&a).filter(|n| **n > 0) {
            *n -= 1;
            continue;
        }
        let reason = if a.contains("reason =") || a.contains("reason=") {
            ""
        } else {
            " (missing `reason = \"…\"`)"
        };
        push(out, p, format!("line {line}: new `{a}`{reason}"));
    }
}

/// For a `uses: <action>@<ref>` line: the text before `@`, and whether `<ref>` is a full
/// commit SHA.
fn pin(line: &str) -> Option<(&str, bool)> {
    let u = line.find("uses:")?;
    let at = u + line[u..].find('@')?;
    let r = line[at + 1..].split_whitespace().next().unwrap_or_default();
    let sha = r.len() == 40 && r.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
    Some((&line[..at], sha))
}

/// Whether every change is a modified workflow file whose only differing lines re-pin the
/// same action to a full commit SHA: the one change that is approved in advance.
fn pin_only(files: &[FileChange]) -> bool {
    !files.is_empty()
        && files.iter().all(|f| {
            let (Some(base), Some(head)) = (&f.base, &f.head) else {
                return false;
            };
            let (b, h): (Vec<&str>, Vec<&str>) = (base.lines().collect(), head.lines().collect());
            f.path.starts_with(".github/workflows/")
                && b.len() == h.len()
                && b.iter().zip(&h).all(|(x, y)| {
                    x == y
                        || matches!((pin(x), pin(y)), (Some((xa, _)), Some((ya, true))) if xa == ya)
                })
        })
}

/// The text of the description's first `## <title>…` heading's section, with HTML comments
/// removed and trimmed; empty when absent. Mirrors `section()` in
/// .github/workflows/review-gate.yml: the title matches case-insensitively as a prefix of
/// the heading text, and the section ends at the next `## ` heading.
fn section(body: &str, title: &str) -> String {
    let lines: Vec<&str> = body.split('\n').collect();
    let title = title.to_lowercase();
    let is_heading = |l: &str| {
        l.strip_prefix("##").is_some_and(|r| {
            let t = r.trim_start();
            t.len() < r.len() && t.to_lowercase().starts_with(&title)
        })
    };
    // A heading must be followed by a newline, so it can't be the last segment.
    let Some(start) = (0..lines.len().saturating_sub(1)).find(|&i| is_heading(lines[i])) else {
        return String::new();
    };
    let ends = |k: usize| {
        lines[k].strip_prefix("##").is_some_and(|r| {
            r.starts_with(char::is_whitespace) || (r.is_empty() && k + 1 < lines.len())
        })
    };
    let end = (start + 1..lines.len())
        .find(|&k| ends(k))
        .unwrap_or(lines.len());
    let mut text = lines[start + 1..end].join("\n");
    while let Some(open) = text.find("<!--") {
        let Some(close) = text[open..].find("-->") else {
            break;
        };
        text.replace_range(open..open + close + 3, "");
    }
    text.trim().to_owned()
}

/// The verdict for a pull request.
fn decide(changes: &[Change], pr: &Pr, pin_only: bool) -> Verdict {
    if changes.is_empty() {
        return Verdict::Pass("no governance changes".into());
    }
    if pr.author == DEPENDABOT && pin_only {
        return Verdict::Pass(
            "pre-approved: Dependabot PR that only re-pins `uses:` references".into(),
        );
    }
    let mut problems = Vec::new();
    if !pr.labels.iter().any(|l| l == LABEL) {
        problems.push(format!("the PR lacks the `{LABEL}` label"));
    }
    let justification = section(&pr.body, SECTION);
    if justification.is_empty() {
        problems.push(format!(
            "the PR description has no non-empty \"## {SECTION}\" section (HTML comments don't count)"
        ));
    }
    if problems.is_empty() {
        Verdict::Pass(format!("labeled `{LABEL}` and justified"))
    } else {
        Verdict::Fail(problems)
    }
}

/// The pull request in a GitHub event payload; `None` for other events.
fn pr_from_event(json: &str) -> Result<Option<Pr>> {
    let v: serde_json::Value = serde_json::from_str(json).context("parsing the event payload")?;
    let Some(pr) = v.get("pull_request") else {
        return Ok(None);
    };
    let text = |p: &str| {
        pr.pointer(p)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let labels = pr
        .get("labels")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|l| l.get("name")?.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    Ok(Some(Pr {
        labels,
        body: text("/body"),
        author: text("/user/login"),
    }))
}

/// Runs git in `root` and returns its stdout.
fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .with_context(|| format!("running `git {}`", args.join(" ")))?;
    if !out.status.success() {
        bail!(
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

/// The merge base of `base` and `HEAD`.
fn merge_base(root: &Path, base: &str) -> Result<String> {
    let out = git(root, &["merge-base", base, "HEAD"]).with_context(|| {
        format!("finding the merge base of `{base}` and HEAD (full history needed)")
    })?;
    Ok(String::from_utf8(out)?.trim().to_owned())
}

/// A file's contents at `rev`.
fn show_file(root: &Path, rev: &str, path: &str) -> Result<String> {
    let out = git(root, &["show", &format!("{rev}:{path}")])?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// The files changed between `mb` and `HEAD`, renames split into delete plus add.
fn changed_files(root: &Path, mb: &str) -> Result<Vec<FileChange>> {
    let out = git(
        root,
        &["diff", "--name-status", "-z", "--no-renames", mb, "HEAD"],
    )?;
    let out = String::from_utf8(out).context("git paths are not UTF-8")?;
    let mut fields = out.split('\0').filter(|s| !s.is_empty());
    let mut files = Vec::new();
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        let base = if status == "A" {
            None
        } else {
            Some(show_file(root, mb, path)?)
        };
        let head = if status == "D" {
            None
        } else {
            Some(show_file(root, "HEAD", path)?)
        };
        files.push(FileChange {
            path: path.to_owned(),
            base,
            head,
        });
    }
    Ok(files)
}

/// Renders the list of governance changes.
fn render(mb: &str, changes: &[Change]) -> String {
    let short = mb.get(..12).unwrap_or(mb);
    if changes.is_empty() {
        return format!("governance: no governance changes since {short}\n");
    }
    let mut out = format!(
        "governance: {} governance change(s) since {short} (docs/process/docs.md#governance):\n",
        changes.len()
    );
    for c in changes {
        let _ = writeln!(out, "  {}: {}", c.path, c.what);
    }
    out
}

/// Entry point for `cargo xtask governance <args>`.
pub(crate) fn run(args: &[String], root: &Path) -> Result<bool> {
    let usage = "usage: cargo xtask governance --base <rev> [--event <event.json>]";
    let (mut base, mut event) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--base" => base = Some(it.next().context(usage)?),
            "--event" => event = Some(PathBuf::from(it.next().context(usage)?)),
            other => bail!("unexpected argument `{other}`\n{usage}"),
        }
    }
    let base = base.context(usage)?;
    let event = event.or_else(|| {
        std::env::var_os("GITHUB_EVENT_PATH")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    });
    let pr = match &event {
        Some(p) => {
            let json =
                std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?;
            pr_from_event(&json)?
        }
        None => None,
    };

    let mb = merge_base(root, base)?;
    let files = changed_files(root, &mb)?;
    let changes = classify(&files);
    eprint!("{}", render(&mb, &changes));

    let Some(pr) = pr else {
        eprintln!("governance: no pull-request payload, so nothing is enforced (listing only)");
        return Ok(true);
    };
    match decide(&changes, &pr, pin_only(&files)) {
        Verdict::Pass(why) => {
            eprintln!("governance: ok ({why})");
            Ok(true)
        }
        Verdict::Fail(problems) => {
            for p in &problems {
                eprintln!("governance: {p}");
            }
            eprintln!(
                "governance: failed; see docs/process/docs.md#governance and docs/RULES.md#R-GOV-001"
            );
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway git repository with a `base` tag, removed on drop even when an assertion
    /// fails.
    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Fixture {
        /// Commits `files` into a fresh repo named after the test and tags it `base`.
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir().join(format!("xtask-gov-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let f = Self(dir);
            for (path, text) in files {
                f.write(path, text);
            }
            f.git(&["init", "-q"]);
            f.commit();
            f.git(&["tag", "base"]);
            f
        }

        fn write(&self, path: &str, text: &str) {
            let p = self.0.join(path);
            std::fs::create_dir_all(p.parent().expect("invariant: files live in the repo"))
                .expect("invariant: temp dir is writable");
            std::fs::write(p, text).expect("invariant: temp dir is writable");
        }

        fn git(&self, args: &[&str]) {
            let ok = Command::new("git")
                .args(args)
                .current_dir(&self.0)
                .output()
                .is_ok_and(|o| o.status.success());
            assert!(ok, "git {args:?} failed");
        }

        fn commit(&self) {
            self.git(&["add", "-A"]);
            self.git(&[
                "-c",
                "user.name=xtask",
                "-c",
                "user.email=xtask@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "change",
            ]);
        }

        /// Writes `files`, commits, and returns the changes and files since `base`.
        fn change(&self, files: &[(&str, &str)]) -> (Vec<Change>, Vec<FileChange>) {
            for (path, text) in files {
                self.write(path, text);
            }
            self.commit();
            let mb = merge_base(&self.0, "base").expect("invariant: base is an ancestor");
            let files = changed_files(&self.0, &mb).expect("invariant: the fixture is readable");
            (classify(&files), files)
        }
    }

    fn whats(changes: &[Change]) -> Vec<String> {
        changes
            .iter()
            .map(|c| format!("{}: {}", c.path, c.what))
            .collect()
    }

    fn pr(labels: &[&str], body: &str, author: &str) -> Pr {
        Pr {
            labels: labels.iter().map(|l| (*l).to_owned()).collect(),
            body: body.to_owned(),
            author: author.to_owned(),
        }
    }

    const JUSTIFIED: &str = "## What\nx\n\n## Governance change\nTightens the gate because…\n";

    const RULES: &str = "<a id=\"s\"></a>\n## S\nText.\n\n<a id=\"R-X-001\"></a>\n### R-X-001: Thing\n<!-- @rule\nstatus = \"active\"\nenforced_by = [\"review\"]\napplies_to = [\"src/**\"]\n-->\nRule.\n";

    #[test]
    fn lint_config_changes_are_flagged() {
        let cargo =
            "[workspace]\nmembers = [\"c\"]\n\n[workspace.lints.clippy]\nunwrap_used = \"deny\"\n";
        let f = Fixture::new(
            "lints",
            &[
                ("clippy.toml", "allow-unwrap-in-tests = true\n"),
                ("Cargo.toml", cargo),
                (
                    "c/Cargo.toml",
                    "[package]\nname = \"c\"\n\n[lints]\nworkspace = true\n",
                ),
            ],
        );
        let (changes, _) = f.change(&[
            ("clippy.toml", "allow-unwrap-in-tests = false\n"),
            ("Cargo.toml", &cargo.replace("\"deny\"", "\"warn\"")),
            (
                "c/Cargo.toml",
                "[package]\nname = \"c\"\n\n[lints.rust]\nunsafe_code = \"allow\"\n",
            ),
        ]);
        assert_eq!(
            whats(&changes),
            vec![
                "Cargo.toml: edits `[workspace.lints]`",
                "c/Cargo.toml: edits a package manifest whose `[lints]` is not exactly `workspace = true`",
                "clippy.toml: edits a protected file",
            ]
        );
    }

    /// A new crate without `[lints]`, or an edit to a crate manifest that has none, opts
    /// out of the workspace lints just as an own `[lints]` table does (review N3 on #17).
    #[test]
    fn manifests_without_inherited_lints_are_flagged() {
        let inherits = "[package]\nname = \"a\"\n\n[lints]\nworkspace = true\n";
        let f = Fixture::new(
            "no-lints",
            &[
                ("Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\"]\n"),
                ("a/Cargo.toml", inherits),
                ("b/Cargo.toml", "[package]\nname = \"b\"\n"),
            ],
        );
        let (changes, _) = f.change(&[
            // Not a package manifest: the root may lack `[lints]`.
            ("Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\", \"c\"]\n"),
            ("a/Cargo.toml", &inherits.replace("\"a\"", "\"a2\"")),
            (
                "b/Cargo.toml",
                "[package]\nname = \"b\"\ndescription = \"x\"\n",
            ),
            ("c/Cargo.toml", "[package]\nname = \"c\"\n"),
            (
                "d/Cargo.toml",
                "[package]\nname = \"d\"\n\n[lints]\nworkspace = true\nrust.unsafe_code = \"allow\"\n",
            ),
        ]);
        assert_eq!(
            whats(&changes),
            vec![
                "b/Cargo.toml: edits a package manifest whose `[lints]` is not exactly `workspace = true`",
                "c/Cargo.toml: adds a package manifest whose `[lints]` is not exactly `workspace = true`",
                "d/Cargo.toml: adds a package manifest whose `[lints]` is not exactly `workspace = true`",
            ]
        );
    }

    #[test]
    fn docs_process_page_is_protected() {
        let f = Fixture::new("main", &[("docs/process/docs.md", "# Docs\n")]);
        let (changes, _) = f.change(&[("docs/process/docs.md", "# Docs\n\nMore.\n")]);
        assert_eq!(
            whats(&changes),
            vec!["docs/process/docs.md: edits a protected file"]
        );
    }

    #[test]
    fn xtask_entry_point_is_protected() {
        let f = Fixture::new("main", &[("xtask/src/main.rs", "fn main() {}\n")]);
        let (changes, _) = f.change(&[("xtask/src/main.rs", "fn main() { todo!() }\n")]);
        assert_eq!(
            whats(&changes),
            vec!["xtask/src/main.rs: edits a protected file"]
        );
    }

    #[test]
    fn lint_deps_allowlist_edits_are_flagged() {
        let src = "const UNSAFE_CRATES: &[&str] = &[\"jstream-platform-windows\"];\n";
        let f = Fixture::new("lint-deps", &[("xtask/src/lint_deps.rs", src)]);
        let (changes, _) = f.change(&[(
            "xtask/src/lint_deps.rs",
            &src.replace("]", ", \"jstream-render\"]"),
        )]);
        assert_eq!(
            whats(&changes),
            vec!["xtask/src/lint_deps.rs: edits a protected file"]
        );
    }

    #[test]
    fn rule_metadata_edits_are_flagged() {
        let f = Fixture::new("rule-keys", &[("docs/RULES.md", RULES)]);
        let edited = RULES
            .replace("applies_to = [\"src/**\"]", "applies_to = [\"src/a/**\"]")
            .replace(
                "status = \"active\"\nenforced_by",
                "status = \"retired\"\nenforced_by",
            )
            .replace("Text.", "Text, reworded.")
            .replace("Rule.", "Rule, reworded.");
        let (changes, _) = f.change(&[("docs/RULES.md", &edited)]);
        assert_eq!(
            whats(&changes),
            vec![
                "docs/RULES.md: rule `R-X-001` `applies_to`: [\"src/**\"] → [\"src/a/**\"]",
                "docs/RULES.md: rule `R-X-001` `status`: \"active\" → \"retired\"",
            ]
        );
    }

    /// A deleted rule is a governance change, in an edited doc and in a deleted one. Text
    /// and sections are not.
    #[test]
    fn deleted_rules_are_flagged() {
        let f = Fixture::new("delete", &[("docs/RULES.md", RULES), ("docs/X.md", RULES)]);
        let cut = RULES
            .find("\n<a id=\"R-X-001\"")
            .expect("invariant: the rule is there");
        f.git(&["rm", "-q", "docs/X.md"]);
        let (changes, _) = f.change(&[("docs/RULES.md", &RULES[..cut].replace("## S", "## T"))]);
        assert_eq!(
            whats(&changes),
            vec![
                "docs/RULES.md: rule `R-X-001` deleted",
                "docs/X.md: rule `R-X-001` deleted",
            ]
        );
    }

    /// A retired rule's ID is never used again.
    #[test]
    fn a_retired_rule_made_active_is_flagged() {
        let base = RULES.replace(
            "status = \"active\"\nenforced_by",
            "status = \"retired\"\nenforced_by",
        );
        let f = Fixture::new("retired-reuse", &[("docs/RULES.md", &base)]);
        let (changes, _) = f.change(&[("docs/RULES.md", RULES)]);
        assert_eq!(
            whats(&changes),
            vec![
                "docs/RULES.md: rule `R-X-001` `status`: \"retired\" → \"active\"",
                "docs/RULES.md: rule `R-X-001` reuses a retired id",
            ]
        );
    }

    /// Attribute text in these tests is written with `\x23` for `#`, so the governance
    /// check's text scan of this file doesn't report the test strings themselves.
    #[test]
    fn new_suppressions_are_flagged() {
        let src = "\x23![allow(clippy::x, reason = \"old\")]\nfn a() {}\n";
        let f = Fixture::new("allow", &[("src/lib.rs", src)]);
        let edited = format!(
            "{src}\x23[allow(dead_code)]\nfn b() {{}}\n\x23[expect(\n    clippy::y,\n    reason = \"r ]\"\n)]\nfn c() {{}}\n// \x23[allow(in_a_comment)]\n"
        );
        let (changes, _) = f.change(&[("src/lib.rs", &edited)]);
        assert_eq!(
            whats(&changes),
            vec![
                "src/lib.rs: line 3: new `\x23[allow(dead_code)]` (missing `reason = \"…\"`)",
                "src/lib.rs: line 5: new `\x23[expect( clippy::y, reason = \"r ]\" )]`",
            ]
        );
    }

    /// `allow` / `expect` inside `cfg_attr`, nested or not, count too; other `cfg_attr`s
    /// and lookalike names don't (review N2 on #17).
    #[test]
    fn suppressions_inside_cfg_attr_are_flagged() {
        let f = Fixture::new("cfg-attr", &[("src/lib.rs", "fn a() {}\n")]);
        let edited = "\x23![cfg_attr(test, allow(dead_code))]\n\
                      \x23[cfg_attr(feature = \"x, y\", derive(Debug), expect(\n    clippy::z,\n    reason = \"r\"\n))]\n\
                      \x23[cfg_attr(unix, cfg_attr(test, allow(unused)))]\n\
                      \x23[cfg_attr(allow, derive(Clone))]\n\
                      \x23[allowed(x)]\n\
                      fn a() {}\n";
        let (changes, _) = f.change(&[("src/lib.rs", edited)]);
        assert_eq!(
            whats(&changes),
            vec![
                "src/lib.rs: line 1: new `\x23![cfg_attr(test, allow(dead_code))]` (missing `reason = \"…\"`)",
                "src/lib.rs: line 2: new `\x23[cfg_attr(feature = \"x, y\", derive(Debug), expect( clippy::z, reason = \"r\" ))]`",
                "src/lib.rs: line 6: new `\x23[cfg_attr(unix, cfg_attr(test, allow(unused)))]` (missing `reason = \"…\"`)",
            ]
        );
    }

    #[test]
    fn ordinary_code_change_is_not_flagged() {
        let f = Fixture::new(
            "plain",
            &[
                ("src/lib.rs", "\x23[allow(x, reason = \"y\")]\nfn a() {}\n"),
                ("docs/RULES.md", RULES),
                ("Cargo.toml", "[workspace]\nmembers = []\n"),
            ],
        );
        let (changes, _) = f.change(&[
            (
                "src/lib.rs",
                "\x23[allow(x, reason = \"y\")]\nfn a() { b() }\nfn b() {}\n",
            ),
            ("src/new.rs", "pub fn n() {}\n"),
            ("docs/RULES.md", &RULES.replace("Rule.", "Rule, clarified.")),
            ("Cargo.toml", "[workspace]\nmembers = [\"c\"]\n"),
            (
                "c/Cargo.toml",
                "[package]\nname = \"c\"\n\n[lints]\nworkspace = true\n",
            ),
        ]);
        assert_eq!(whats(&changes), Vec::<String>::new());
        assert_eq!(
            decide(&changes, &Pr::default(), false),
            Verdict::Pass("no governance changes".into())
        );
    }

    #[test]
    fn missing_label_or_section_fails_and_both_pass() {
        let f = Fixture::new("label", &[("deny.toml", "a = 1\n")]);
        let (changes, _) = f.change(&[("deny.toml", "a = 2\n")]);
        let fail = |p: &Pr| match decide(&changes, p, false) {
            Verdict::Fail(problems) => problems.len(),
            Verdict::Pass(_) => 0,
        };
        assert_eq!(fail(&pr(&[], "", "a")), 2);
        assert_eq!(fail(&pr(&[], JUSTIFIED, "a")), 1, "label missing");
        assert_eq!(
            fail(&pr(&[LABEL], "## What\nx\n", "a")),
            1,
            "section missing"
        );
        let empty =
            "## Governance change\n<!-- Required with the label -->\n\n## Review override\nx\n";
        assert_eq!(fail(&pr(&[LABEL], empty, "a")), 1, "comment-only section");
        assert_eq!(fail(&pr(&[LABEL], JUSTIFIED, "a")), 0);
    }

    const WORKFLOW: &str = "jobs:\n  a:\n    steps:\n      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1\n      - run: cargo test\n";

    #[test]
    fn dependabot_pin_only_change_is_pre_approved() {
        let f = Fixture::new("pin", &[(".github/workflows/ci.yml", WORKFLOW)]);
        let bumped = WORKFLOW.replace(
            "3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1",
            "0123456789abcdef0123456789abcdef01234567 # v7.1.0",
        );
        let (changes, files) = f.change(&[(".github/workflows/ci.yml", &bumped)]);
        assert!(pin_only(&files));
        assert!(matches!(
            decide(&changes, &pr(&[], "", DEPENDABOT), true),
            Verdict::Pass(why) if why.contains("pre-approved")
        ));
        // The same diff from anyone else needs the label.
        assert!(matches!(
            decide(&changes, &pr(&[], "", "someone"), true),
            Verdict::Fail(_)
        ));
    }

    #[test]
    fn dependabot_change_beyond_pins_is_not_pre_approved() {
        let f = Fixture::new(
            "pin-plus",
            &[
                (".github/workflows/ci.yml", WORKFLOW),
                ("deny.toml", "a = 1\n"),
            ],
        );
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let bumped = WORKFLOW.replace("3d3c42e5aac5ba805825da76410c181273ba90b1", sha);
        let cases: [&[(&str, &str)]; 4] = [
            // A step edit alongside the pin bump.
            &[(
                ".github/workflows/ci.yml",
                &bumped.replace("cargo test", "true"),
            )],
            // A tag instead of a SHA.
            &[(
                ".github/workflows/ci.yml",
                &WORKFLOW.replace("3d3c42e5aac5ba805825da76410c181273ba90b1", "v8"),
            )],
            // A different action.
            &[(
                ".github/workflows/ci.yml",
                &bumped.replace("actions/checkout", "evil/checkout"),
            )],
            // Another governed file.
            &[
                (".github/workflows/ci.yml", &bumped),
                ("deny.toml", "a = 2\n"),
            ],
        ];
        for (k, case) in cases.into_iter().enumerate() {
            f.git(&["checkout", "-q", "-B", &format!("case{k}"), "base"]);
            let (changes, files) = f.change(case);
            assert!(!pin_only(&files), "case {k}");
            assert!(
                matches!(
                    decide(&changes, &pr(&[], "", DEPENDABOT), pin_only(&files)),
                    Verdict::Fail(_)
                ),
                "case {k}"
            );
        }
    }

    /// Same results as review-gate.yml's `section()` on the cases that matter.
    #[test]
    fn section_matches_review_gate() {
        let body = "## What\nx\n## governance change (why)\n<!-- hint -->\nReal text.\n### Sub\nmore\n## Review override\ny";
        assert_eq!(section(body, SECTION), "Real text.\n### Sub\nmore");
        assert_eq!(
            section("## Governance change\n<!-- only -->\n", SECTION),
            ""
        );
        assert_eq!(
            section("## Governance change", SECTION),
            "",
            "no newline after heading"
        );
        assert_eq!(
            section("##Governance change\nx\n", SECTION),
            "",
            "needs a space"
        );
        assert_eq!(section("## Governance change\r\nwhy\r\n", SECTION), "why");
        assert_eq!(
            section("## Governance change\na <!-- open\n", SECTION),
            "a <!-- open"
        );
    }

    #[test]
    fn event_payload_is_read() {
        let json = r#"{"action":"labeled","pull_request":{"body":null,"user":{"login":"dependabot[bot]"},"labels":[{"name":"governance-approved"},{"name":"x"}]}}"#;
        let p = pr_from_event(json)
            .expect("invariant: valid JSON")
            .expect("invariant: has a PR");
        assert_eq!(p.labels, vec![LABEL, "x"]);
        assert_eq!((p.body.as_str(), p.author.as_str()), ("", DEPENDABOT));
        assert!(
            pr_from_event(r#"{"ref":"refs/heads/main"}"#)
                .expect("invariant: valid JSON")
                .is_none()
        );
        assert!(pr_from_event("not json").is_err());
    }
}
