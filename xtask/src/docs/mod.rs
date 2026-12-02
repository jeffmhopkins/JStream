//! `cargo xtask docs`: checks the docs and writes their generated blocks
//! (docs/process/docs.md).

mod check;
mod crates;
pub(crate) mod generate;
mod govern;
pub(crate) mod parse;
mod reference;
mod summary;
mod test_list;

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

pub(crate) use parse::Diag;

/// Whether `path` is a doc the checks read: Markdown outside `.github/`, except the
/// licences and the decision-record template.
pub(crate) fn is_tracked(path: &str) -> bool {
    path.ends_with(".md")
        && !path.starts_with(".github/")
        && !path.starts_with("LICENSE")
        && path != "docs/adr/TEMPLATE.md"
}

/// The roadmap's items, as data.
const PROGRESS: &str = "docs/progress.toml";

/// All files tracked by git under `root`, sorted.
fn git_files(root: &Path) -> Result<Vec<String>> {
    let out = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root)
        .output()
        .context("running `git ls-files`")?;
    if !out.status.success() {
        bail!(
            "`git ls-files` failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let mut paths: Vec<String> = String::from_utf8(out.stdout)?
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    paths.sort();
    Ok(paths)
}

/// Parsed docs plus everything the checks need.
struct Loaded {
    files: Vec<String>,
    docs: Vec<parse::Doc>,
    parse_diags: Vec<Diag>,
}

fn load(root: &Path) -> Result<Loaded> {
    let files = git_files(root)?;
    let mut parse_diags = Vec::new();
    let mut docs = Vec::new();
    for p in files.iter().filter(|p| is_tracked(p)) {
        let text = std::fs::read_to_string(root.join(p)).with_context(|| format!("reading {p}"))?;
        docs.push(parse::parse(p, &text, &mut parse_diags));
    }
    Ok(Loaded {
        files,
        docs,
        parse_diags,
    })
}

/// Rewrites every `@generated` block from its source, as `docs generate` does: the
/// decision records' status banners and index, the UI features summary and the reference
/// pages. Returns what was written and the problems that stopped a block.
pub(crate) fn write_generated(root: &Path) -> Result<generate::Generated> {
    let l = load(root)?;
    let mut g = generate::generate(&l.docs);
    let (ui, problems) = summary::generate(&l.docs);
    g.files
        .extend(ui.map(|(path, line, text)| (path, Some(line), text)));
    g.problems.extend(problems);
    let (pages, problems) = reference::generate(root, &l.files, &l.docs);
    g.files.extend(pages);
    g.problems.extend(problems);
    for (path, _, text) in &g.files {
        if let Some(dir) = root.join(path).parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(root.join(path), text).with_context(|| format!("writing {path}"))?;
    }
    Ok(g)
}

/// Runs every check over the repository at `root` and returns the diagnostics.
pub(crate) fn check_repo(root: &Path) -> Result<Vec<Diag>> {
    let l = load(root)?;
    let read =
        |p: &str| std::fs::read_to_string(root.join(p)).with_context(|| format!("reading {p}"));
    let repo = check::Repo {
        root,
        docs: &l.docs,
        facts: read("docs/facts.toml")?
            .parse()
            .context("parsing docs/facts.toml")?,
        rules_md: read("docs/RULES.md")?,
        files: &l.files,
    };
    let mut diags = l.parse_diags;
    // The roadmap's data file has no generator or schema check left; it must still parse.
    if l.files.iter().any(|f| f == PROGRESS)
        && let Err(e) = read(PROGRESS)?.parse::<toml::Table>()
    {
        diags.push(Diag {
            path: PROGRESS.to_owned(),
            line: 1,
            msg: format!("not valid TOML: {}", e.message()),
            warning: false,
        });
    }
    diags.extend(check::check(&repo));
    diags.extend(generate::check(&l.docs));
    diags.extend(summary::check(&l.docs));
    diags.extend(reference::check(root, &l.files, &l.docs));
    diags.sort();
    diags.dedup();
    Ok(diags)
}

/// `arg` as a repo-relative path with `/` separators. Absolute paths must be inside `root`.
/// They are compared after canonicalizing both sides, so Windows verbatim paths and
/// symlinks work; the argument may not exist yet, so its deepest existing ancestor is
/// canonicalized and the rest re-appended. `..` components are resolved
/// lexically first, so `<repo>/nope/../../x` is reported as outside the repository rather
/// than as having no existing ancestor.
fn repo_path(root: &Path, arg: &str) -> Result<String> {
    let p = Path::new(arg);
    let rel = if p.is_absolute() {
        let root = root.canonicalize().context("resolving the repo root")?;
        let mut lexical = std::path::PathBuf::new();
        for c in p.components() {
            match c {
                std::path::Component::CurDir => {}
                // `..` at the root stays at the root, as the OS resolves it.
                std::path::Component::ParentDir => {
                    lexical.pop();
                }
                other => lexical.push(other),
            }
        }
        let mut existing = lexical.as_path();
        let mut rest = Vec::new();
        let base = loop {
            if let Ok(c) = existing.canonicalize() {
                break c;
            }
            rest.push(existing.file_name().context("no existing ancestor")?);
            existing = existing.parent().context("no existing ancestor")?;
        };
        let full = rest.iter().rev().fold(base, |acc, part| acc.join(part));
        full.strip_prefix(&root)
            .with_context(|| format!("`{arg}` is outside the repository"))?
            .to_path_buf()
    } else {
        p.to_path_buf()
    };
    check::normalize(&rel).with_context(|| format!("`{arg}` escapes the repository"))
}

/// `text` without its retired metadata: an `@doc` block at the top, with the blank line
/// after it, and every `@section` block outside a code fence. What `docs strip` writes,
/// for a merge that brings such blocks back from a branch that still has them.
fn strip_blocks(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let open = generate::outside_fences(&lines);
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let block = (i == 0 && lines[i].starts_with("<!-- @doc"))
            || (open[i] && lines[i].starts_with("<!-- @section"));
        let end = block
            .then(|| (i..lines.len()).find(|&k| lines[k].trim_end().ends_with("-->")))
            .flatten();
        match end {
            Some(end) => {
                i = end + 1;
                if end + 1 < lines.len() && out.is_empty() && lines[end + 1].trim().is_empty() {
                    i += 1;
                }
            }
            None => {
                out.push(lines[i]);
                i += 1;
            }
        }
    }
    generate::join(&out, text)
}

/// Prints what `docs check` found. Errors are listed. So are warnings, except the three
/// classes that only warn while the docs are rewritten (broken links, budgets, history
/// markers): those are counted, and listed with `--all`.
fn report(diags: &[Diag], all: bool) -> bool {
    let classes = [check::LINK, check::BUDGET, check::HISTORY];
    let class = |d: &Diag| {
        classes
            .into_iter()
            .find(|c| d.warning && d.msg.starts_with(&format!("{c}: ")))
    };
    for d in diags.iter().filter(|d| all || class(d).is_none()) {
        let kind = if d.warning { "warning: " } else { "" };
        eprintln!("{}:{}: {kind}{}", d.path, d.line, d.msg);
    }
    let errors = diags.iter().filter(|d| !d.warning).count();
    let warnings = diags.len() - errors;
    let counts: Vec<String> = classes
        .into_iter()
        .map(|c| (c, diags.iter().filter(|d| class(d) == Some(c)).count()))
        .filter(|(_, n)| *n > 0)
        .map(|(c, n)| format!("{n} {c}"))
        .collect();
    let detail = if counts.is_empty() || all {
        String::new()
    } else {
        format!(": {}; list them with `--all`", counts.join(", "))
    };
    if errors == 0 {
        eprintln!("docs check: ok ({warnings} warning(s){detail})");
    } else {
        eprintln!("docs check: {errors} problem(s), {warnings} warning(s){detail}");
    }
    errors == 0
}

pub(crate) fn run(args: &[String], root: &Path) -> Result<bool> {
    match args.first().map(String::as_str) {
        Some("check") => {
            let all = match args {
                [_] => false,
                [_, flag] if flag == "--all" => true,
                _ => bail!("usage: cargo xtask docs check [--all]"),
            };
            Ok(report(&check_repo(root)?, all))
        }
        Some("generate") => {
            let [_] = args else {
                bail!("usage: cargo xtask docs generate");
            };
            let g = write_generated(root)?;
            for d in &g.problems {
                eprintln!("{}:{}: {}", d.path, d.line, d.msg);
            }
            for (path, _, _) in &g.files {
                eprintln!("generated {path}");
            }
            if g.files.iter().any(|(_, line, _)| line.is_none()) {
                eprintln!(
                    "note: new files must be added with `git add` before `docs check` sees them"
                );
            }
            eprintln!(
                "docs generate: {} file(s) written, {} problem(s)",
                g.files.len(),
                g.problems.len()
            );
            Ok(g.problems.is_empty())
        }
        Some("for") => {
            let [_, arg] = args else {
                bail!("usage: cargo xtask docs for <path>");
            };
            let path = repo_path(root, arg)?;
            let l = load(root)?;
            let g = govern::governing(&l.docs, &l.files, &path);
            eprint!("{}", govern::render(&path, &g));
            // Paths are repo-relative wherever you run from; flag the likely mistake of
            // passing a path relative to a subdirectory.
            let parent = Path::new(&path).parent().unwrap_or(Path::new(""));
            if !l.files.contains(&path) && !root.join(parent).is_dir() {
                eprintln!(
                    "\nnote: `{path}` is not tracked and its directory does not exist; paths are \
                     relative to the repository root"
                );
            }
            Ok(true)
        }
        Some("strip") => {
            let [_] = args else {
                bail!("usage: cargo xtask docs strip");
            };
            let l = load(root)?;
            let mut n = 0;
            for d in l
                .docs
                .iter()
                .filter(|d| !d.path.starts_with(check::ADR_DIR))
            {
                let text = strip_blocks(&d.text);
                if text != d.text {
                    std::fs::write(root.join(&d.path), text)
                        .with_context(|| format!("writing {}", d.path))?;
                    eprintln!("stripped {}", d.path);
                    n += 1;
                }
            }
            eprintln!("docs strip: {n} file(s) rewritten");
            Ok(true)
        }
        _ => bail!("usage: cargo xtask docs check [--all] | generate | for <path> | strip"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_file_filter() {
        assert!(is_tracked("README.md"));
        assert!(is_tracked("docs/adr/0001-x.md"));
        assert!(is_tracked("crates/jstream-types/README.md"));
        assert!(!is_tracked("docs/adr/TEMPLATE.md"));
        assert!(!is_tracked(".github/pull_request_template.md"));
        assert!(!is_tracked("Cargo.toml"));
    }

    /// A throwaway git repository, removed on drop even when an assertion fails.
    struct Fixture(std::path::PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Fixture {
        /// Writes `files` into a fresh repo named after the test, then `git add`s them.
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir().join(format!("xtask-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let f = Self(dir);
            for (path, text) in files {
                f.write(path, text);
            }
            f.git(&["init", "-q"]);
            f.git(&["add", "-A"]);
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

        /// `docs check` messages containing `needle`.
        fn diags(&self, needle: &str) -> Vec<String> {
            check_repo(&self.0)
                .expect("invariant: the fixture is readable")
                .into_iter()
                .filter(|d| d.msg.contains(needle))
                .map(|d| format!("{}:{}: {}", d.path, d.line, d.msg))
                .collect()
        }
    }

    /// Files `check_repo` reads; empty is fine for these tests.
    const REGISTRIES: [(&str, &str); 2] = [("docs/facts.toml", ""), ("docs/RULES.md", "")];

    /// A `test:` entry must name a test, or a module of tests, that exists; a crate on the
    /// crate map that doesn't exist yet makes it pending.
    #[test]
    fn test_entries_must_name_a_test() {
        let rule = |id: &str, test: &str| {
            format!(
                "<a id=\"{id}\"></a>\n### {id}: Thing\n<!-- @rule\nstatus = \"active\"\nenforced_by = [\"test:{test}\"]\napplies_to = [\"crates/**\"]\n-->\nRule.\n\n"
            )
        };
        let rules = format!(
            "<!-- @doc\nid = \"R\"\nkind = \"normative\"\nstatus = \"active\"\n-->\n{}{}{}{}{}{}{}",
            rule("R-X-001", "jstream_a::tests::works"),
            rule("R-X-002", "jstream_a::tests"),
            rule("R-X-003", "jstream_a::works"),
            rule("R-X-004", "jstream_planned::anything"),
            rule("R-X-005", "jstream_typo::works"),
            // An existing crate is named by its package, not its directory.
            rule("R-X-006", "jstream_b_dir::works"),
            rule("R-X-007", "jstream_b_pkg::works"),
        );
        let arch = "<!-- @doc\nid = \"ARCH\"\nstatus = \"active\"\n-->\n<a id=\"crate-map\"></a>\n## Crates\n<!-- @section\ncovers = [\"crates/**\"]\n-->\n`jstream-a` and `jstream-planned`.\n";
        let mut files = REGISTRIES.to_vec();
        files.extend([
            ("docs/R.md", rules.as_str()),
            ("docs/ARCHITECTURE.md", arch),
            (
                "crates/jstream-a/Cargo.toml",
                "[package]\nname = \"jstream-a\"\n",
            ),
            (
                "crates/jstream-a/src/lib.rs",
                "//! Docs: docs/ARCHITECTURE.md#crate-map\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn works() {}\n}\n",
            ),
            (
                "crates/jstream-b-dir/Cargo.toml",
                "[package]\nname = \"jstream-b-pkg\"\n",
            ),
            (
                "crates/jstream-b-dir/src/lib.rs",
                "//! Docs: docs/ARCHITECTURE.md#crate-map\n#[test]\nfn works() {}\n",
            ),
        ]);
        let f = Fixture::new("test-entries", &files);
        let bad = f.diags("`enforced_by` entry `test:");
        assert_eq!(bad.len(), 3, "{bad:?}");
        assert!(
            bad[2].contains("R-X-006") && bad[2].contains("`jstream_b_dir`"),
            "{bad:?}"
        );
        assert!(
            bad[0].contains("R-X-003") && bad[0].contains("names no test"),
            "{bad:?}"
        );
        assert!(
            bad[1].contains("R-X-005") && bad[1].contains("`jstream_typo`"),
            "{bad:?}"
        );
    }

    /// A `lint:` entry must be set above `allow` in `[workspace.lints]`, and a
    /// `deny:` entry must name a section of `deny.toml`.
    #[test]
    fn lint_and_deny_entries_must_be_configured() {
        let rule = |id: &str, entry: &str| {
            format!(
                "<a id=\"{id}\"></a>\n### {id}: Thing\n<!-- @rule\nstatus = \"active\"\nenforced_by = [\"{entry}\"]\napplies_to = [\"crates/**\"]\n-->\nRule.\n\n"
            )
        };
        let rules = format!(
            "<!-- @doc\nid = \"R\"\nkind = \"normative\"\nstatus = \"active\"\n-->\n{}{}{}{}{}{}{}{}{}",
            rule("R-X-001", "lint:missing_docs"),
            rule("R-X-002", "lint:clippy::unwrap_used"),
            rule("R-X-003", "lint:clippy::print_stdout"),
            rule("R-X-004", "lint:clippy::not_configured"),
            rule("R-X-005", "lint:unwrap_used"),
            rule("R-X-006", "deny:bans"),
            rule("R-X-007", "deny:nope"),
            // A tool other than clippy has its own table.
            rule("R-X-008", "lint:rustdoc::broken_intra_doc_links"),
            rule("R-X-009", "lint:broken_intra_doc_links"),
        );
        let cargo = "[workspace]\nmembers = []\n\n[workspace.lints.rust]\nmissing_docs = \"warn\"\n\n[workspace.lints.clippy]\nunwrap_used = { level = \"deny\", priority = 1 }\nprint_stdout = \"allow\"\n\n[workspace.lints.rustdoc]\nbroken_intra_doc_links = \"warn\"\n";
        let deny = "[advisories]\nversion = 2\n\n[bans]\nmultiple-versions = \"warn\"\n";
        let mut files = REGISTRIES.to_vec();
        files.extend([
            ("docs/R.md", rules.as_str()),
            ("Cargo.toml", cargo),
            ("deny.toml", deny),
        ]);
        let f = Fixture::new("lint-deny-entries", &files);
        let bad = f.diags("`enforced_by` entry `");
        let ids: Vec<&str> = bad.iter().filter_map(|d| d.split('`').nth(1)).collect();
        // `print_stdout` is `allow`; `unwrap_used` is a clippy lint, not a rustc one.
        assert_eq!(
            ids,
            ["R-X-003", "R-X-004", "R-X-005", "R-X-007", "R-X-009"],
            "{bad:?}"
        );
    }

    /// Outside the decision records, links, budgets and history markers are checked, and
    /// metadata blocks are refused.
    #[test]
    fn docs_are_checked_and_decision_records_are_left_alone() {
        let adr = "<!-- @doc\nid = \"ADR-0001\"\ntitle = \"T\"\nkind = \"adr\"\nstatus = \"accepted\"\n-->\n\n# ADR-0001: T\n\n<!-- @generated begin adr-status -->\n> **Status:** accepted\n<!-- @generated end adr-status -->\n\nSee [gone](../GONE.md) and (#12).\n";
        let guide = "<!-- @doc\nid = \"G\"\n-->\n# Guide\n\n## Set up\n\nSee [a](#set-up), [b](#nope), [c](missing.md), [d](../README.md#top) and\n[e](https://example.com/x). Decided in ADR-0001 (#34).\n";
        let mut files = REGISTRIES.to_vec();
        files.extend([
            ("docs/adr/0001-t.md", adr),
            ("docs/guide.md", guide),
            ("README.md", "<a id=\"top\"></a>\n# Readme\n"),
        ]);
        let f = Fixture::new("soft-checks", &files);
        let _ = write_generated(&f.0).expect("invariant: the fixture is writable");
        f.git(&["add", "-A"]);
        let all: Vec<String> = check_repo(&f.0)
            .expect("invariant: the fixture is readable")
            .into_iter()
            .filter(|d| d.path.starts_with("docs/guide") || d.path.starts_with("docs/adr"))
            .map(|d| {
                format!(
                    "{}:{}: {}{}",
                    d.path,
                    d.line,
                    if d.warning { "warning: " } else { "" },
                    d.msg
                )
            })
            .collect();
        assert_eq!(
            all,
            [
                "docs/guide.md:1: `@doc` blocks are retired: run `cargo xtask docs strip`",
                "docs/guide.md:8: warning: link: `#nope`: no anchor `nope` in docs/guide.md",
                "docs/guide.md:8: warning: link: `missing.md`: `docs/missing.md` does not exist",
                "docs/guide.md:9: warning: history: `ADR-0001`: docs describe the current state, not how it came to be",
            ]
        );
    }

    #[test]
    fn applies_to_typos_warn() {
        let arch = "<a id=\"crate-map\"></a>\n## Crate map\n| `jstream-planned` | later |\n| 6 | `apps/*` | `jstream-app` (links `jstream-planned`) |\n";
        let rules = "<a id=\"R-A-001\"></a>\n### R-A-001: Globs\n<!-- @rule\nstatus = \"active\"\napplies_to = [\"crates/jstream-x/**\", \"crates/jstream-planned/**\", \"crates/jstrem-typo/**\", \"crates/*/src/**\", \"apps/jstream-app/**\", \"apps/jstream-x/**\", \"crates/jstream-app/**\"]\n-->\nText.\n";
        let f = Fixture::new(
            "warnings",
            &[
                ("docs/facts.toml", ""),
                ("docs/RULES.md", rules),
                ("docs/ARCHITECTURE.md", arch),
                ("crates/jstream-x/Cargo.toml", ""),
                ("crates/jstream-x/src/lib.rs", "//! X.\n"),
            ],
        );
        let all = check_repo(&f.0).expect("invariant: the fixture is readable");
        let warnings: Vec<String> = all
            .iter()
            .filter(|d| d.warning)
            .map(|d| format!("{}: {}", d.path, d.msg))
            .collect();
        let typo = |name: &str| {
            format!(
                "docs/RULES.md: rule `R-A-001`: `applies_to` names crate `{name}`, which neither exists nor appears in the crate map of docs/ARCHITECTURE.md (typo?)"
            )
        };
        assert_eq!(
            warnings,
            [
                typo("apps/jstream-x"),
                typo("crates/jstream-app"),
                typo("crates/jstrem-typo")
            ]
        );
    }

    #[test]
    fn strip_removes_doc_and_section_blocks_only() {
        let text = "<!-- @doc\nid = \"X\"\n-->\n\n# X\n\n<a id=\"s\"></a>\n## S\n<!-- @section\ncovers = []\n-->\nText.\n\n```\n<!-- @section\n-->\n```\n\n### R-X-001: R\n<!-- @rule\nstatus = \"active\"\n-->\n";
        let want = "# X\n\n<a id=\"s\"></a>\n## S\nText.\n\n```\n<!-- @section\n-->\n```\n\n### R-X-001: R\n<!-- @rule\nstatus = \"active\"\n-->\n";
        assert_eq!(strip_blocks(text), want);
        assert_eq!(strip_blocks(want), want);
    }

    /// The repository's own docs must pass. This is what the `docs` CI job enforces.
    #[test]
    fn repository_docs_pass() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let diags = check_repo(&root).expect("invariant: the repo is readable");
        let report: Vec<String> = diags
            .iter()
            .filter(|d| !d.warning)
            .map(|d| format!("{}:{}: {}", d.path, d.line, d.msg))
            .collect();
        assert!(
            report.is_empty(),
            "docs check failed:\n{}",
            report.join("\n")
        );
    }
}
