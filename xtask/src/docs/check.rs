//! The checks over the parsed docs (docs/process/docs.md): rule metadata, facts,
//! conflict markers, decision-record metadata, links, size budgets and history markers.
//! Generated blocks are checked in `generate.rs` and `summary.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use super::crates;
use super::parse::{Diag, Doc};
use super::test_list::{Resolved, TestList};

const DOC_KEYS: &[&str] = &["id", "title", "kind", "status", "tier", "superseded_by"];
const RULE_KEYS: &[&str] = &["status", "enforced_by", "applies_to", "replaced_by"];
const ADR_STATUSES: &[&str] = &["proposed", "accepted", "superseded", "rejected"];
/// Decision records numbered from here on declare a `tier`.
const TIER_REQUIRED_FROM: u32 = 17;
/// Where decision records live. Their text is history: it is left out of the link,
/// budget and history-marker checks.
pub(crate) const ADR_DIR: &str = "docs/adr/";
/// The one doc that may name decision records by number.
const DECISIONS: &str = "docs/DECISIONS.md";

/// The prefix of a broken-link finding.
pub(crate) const LINK: &str = "link";
/// The prefix of a size-budget finding.
pub(crate) const BUDGET: &str = "budget";
/// The prefix of a history-marker finding.
pub(crate) const HISTORY: &str = "history";
/// Whether the link, budget and history findings fail the check. They only warn while
/// the docs are being rewritten to fit them.
const STRICT: bool = false;

/// The line budget of each hand-written doc (R-DOC-013): the first glob that matches a
/// path sets it, and a doc that matches none has no budget. Raising a number here is a
/// governance change (R-GOV-001).
const BUDGETS: &[(&str, usize)] = &[
    // The generated reference pages have a cap of their own: an index, not a dump.
    ("docs/reference/*.md", 1000),
    ("README.md", 200),
    ("CLAUDE.md", 120),
    ("REVIEW.md", 200),
    ("ROADMAP.md", 120),
    ("docs/ARCHITECTURE.md", 500),
    ("docs/SECURITY-MODEL.md", 350),
    ("crates/jstream-core/README.md", 300),
    ("crates/jstream-render/README.md", 300),
    ("crates/jstream-ui/README.md", 300),
    ("crates/jstream-protocol/README.md", 200),
    ("crates/jstream-sources/README.md", 200),
    ("crates/jstream-graph/README.md", 200),
    ("apps/jstream-daemon/README.md", 200),
    ("crates/jstream-ui/tests/e2e/README.md", 100),
    ("{crates,apps}/*/README.md", 150),
];
/// The longest line a doc may have outside tables, code and lines that hold a link.
const MAX_LINE: usize = 120;

/// Everything the checks need, loaded from the repository.
pub(crate) struct Repo<'a> {
    pub(crate) root: &'a Path,
    pub(crate) docs: &'a [Doc],
    /// `docs/facts.toml`, parsed.
    pub(crate) facts: toml::Table,
    /// Raw text of `docs/RULES.md`, for the R-GIT-003 check table.
    pub(crate) rules_md: String,
    /// Every tracked file, sorted.
    pub(crate) files: &'a [String],
}

/// Runs every check; returns the diagnostics found.
pub(crate) fn check(repo: &Repo<'_>) -> Vec<Diag> {
    let mut out = Vec::new();
    let by_path: BTreeMap<&str, &Doc> = repo.docs.iter().map(|d| (d.path.as_str(), d)).collect();
    let facts = check_facts_registry(repo, &mut out);
    let ci_checks = ci_check_names(&repo.rules_md);
    if ci_checks.is_empty() {
        out.push(diag(
            "docs/RULES.md",
            1,
            "could not find the R-GIT-003 check table".into(),
        ));
    }

    let known = crates::known_crates(repo.docs, repo.files);
    let tests = test_list(repo);
    let lints = workspace_lints(repo.root);
    let deny = deny_sections(repo.root);
    // Crate-map crates that don't exist yet, by crate name: `known` also holds every
    // existing crate directory, whose name may differ from its package.
    let existing: BTreeSet<&str> = crates::crates(repo.files)
        .into_iter()
        .map(|(d, _)| d)
        .collect();
    let planned: BTreeSet<String> = known
        .iter()
        .filter(|d| !existing.contains(d.as_str()))
        .filter_map(|d| d.rsplit('/').next().map(|n| n.replace('-', "_")))
        .collect();
    let refs = RuleRefs {
        ci_checks: &ci_checks,
        known_crates: &known,
        planned: &planned,
        tests: &tests,
        lints: &lints,
        deny_sections: &deny,
    };
    let mut ids: BTreeMap<&str, &str> = BTreeMap::new();
    for doc in repo.docs {
        let record = doc.path.starts_with(ADR_DIR);
        if record {
            check_doc_meta(doc, &mut out);
        } else if let Some(line) = doc.doc_block {
            out.push(diag(
                &doc.path,
                line,
                "`@doc` blocks are retired: run `cargo xtask docs strip`".into(),
            ));
        }
        check_conflict_markers(doc, &mut out);
        if let Some(id) = doc.meta_str("id")
            && let Some(other) = ids.insert(id, &doc.path)
        {
            out.push(diag(
                &doc.path,
                1,
                format!("duplicate doc id `{id}` (also in {other})"),
            ));
        }
        let mut seen = BTreeSet::new();
        for (a, line) in &doc.anchors {
            if !seen.insert(a.as_str()) {
                out.push(diag(&doc.path, *line, format!("duplicate anchor `{a}`")));
            }
        }
        for r in &doc.rules {
            if let Some(meta) = &r.meta {
                check_rule_meta(doc, r.line, &r.id, meta, &refs, &mut out);
            }
        }
        for f in &doc.facts {
            match facts.get(f.id.as_str()) {
                None => out.push(diag(&doc.path, f.line, format!("unknown fact `{}`", f.id))),
                Some(value) if !f.before.trim_end().ends_with(value.as_str()) => out.push(diag(
                    &doc.path,
                    f.line,
                    format!(
                        "fact `{}` must be written right before its marker as `{value}`",
                        f.id
                    ),
                )),
                Some(_) => {}
            }
        }
        if record {
            continue;
        }
        for link in &doc.links {
            check_link(repo, doc, &link.dest, link.line, &by_path, &mut out);
        }
        check_budget(doc, &mut out);
        // The reference pages are generated: they quote the code's own text.
        if doc.path != DECISIONS && !doc.path.starts_with(super::reference::DIR) {
            check_history(doc, &mut out);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A finding of one of the three classes that only warn for now: `class: message`.
fn soft(class: &str, path: &str, line: usize, msg: &str) -> Diag {
    Diag {
        warning: !STRICT,
        ..diag(path, line, format!("{class}: {msg}"))
    }
}

fn diag(path: &str, line: usize, msg: String) -> Diag {
    Diag {
        path: path.to_owned(),
        line,
        msg,
        warning: false,
    }
}

/// Refuses git conflict markers left in a doc, as a merge whose conflicts were committed
/// unresolved leaves them: `<<<<<<<`, `|||||||` and `>>>>>>>` at the start of a line, alone
/// or before a space, and `=======` alone on a line inside an open `<<<<<<<` hunk. Outside
/// one, a lone `=======` is a setext heading underline.
fn check_conflict_markers(doc: &Doc, out: &mut Vec<Diag>) {
    let mut open = false;
    for (i, line) in doc.text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        let marker = |m: &str| {
            line.strip_prefix(m)
                .is_some_and(|r| r.is_empty() || r.starts_with(' '))
        };
        let found = if marker("<<<<<<<") {
            open = true;
            "<<<<<<<"
        } else if marker(">>>>>>>") {
            open = false;
            ">>>>>>>"
        } else if marker("|||||||") {
            "|||||||"
        } else if open && line == "=======" {
            "======="
        } else {
            continue;
        };
        out.push(diag(
            &doc.path,
            i + 1,
            format!("git conflict marker `{found}`: resolve the merge conflict before committing"),
        ));
    }
}

/// Checks the `@doc` block of a decision record.
fn check_doc_meta(doc: &Doc, out: &mut Vec<Diag>) {
    let Some(meta) = &doc.meta else { return };
    for k in meta.keys() {
        if !DOC_KEYS.contains(&k.as_str()) {
            out.push(diag(&doc.path, 1, format!("unknown `@doc` key `{k}`")));
        }
    }
    for k in ["id", "title", "kind", "status"] {
        if doc.meta_str(k).is_none() {
            out.push(diag(&doc.path, 1, format!("`@doc` needs a string `{k}`")));
        }
    }
    let kind = doc.meta_str("kind").unwrap_or_default();
    let status = doc.meta_str("status").unwrap_or_default();
    if kind == "generated" {
        return; // the index
    }
    if kind != "adr" {
        out.push(diag(&doc.path, 1, format!("unknown kind `{kind}`")));
        return;
    }
    if !ADR_STATUSES.contains(&status) {
        out.push(diag(
            &doc.path,
            1,
            format!("status `{status}` is not valid for a decision record"),
        ));
    }
    let number = doc
        .meta_str("id")
        .and_then(|id| id.strip_prefix("ADR-"))
        .and_then(|n| n.parse::<u32>().ok());
    let tier = doc.meta_str("tier");
    if number.is_some_and(|n| n >= TIER_REQUIRED_FROM) && tier.is_none() {
        out.push(diag(
            &doc.path,
            1,
            "decision records from ADR-0017 on need `tier` (R-GOV-005)".into(),
        ));
    }
    if let Some(t) = tier
        && t != "maintainer"
        && t != "agent"
    {
        out.push(diag(
            &doc.path,
            1,
            format!("tier `{t}` must be `maintainer` or `agent`"),
        ));
    }
    if (status == "superseded") != doc.meta_str("superseded_by").is_some() {
        out.push(diag(
            &doc.path,
            1,
            "`superseded_by` is required exactly when status is `superseded`".into(),
        ));
    }
}

/// What a rule's `applies_to` and `enforced_by` entries are checked against.
struct RuleRefs<'a> {
    ci_checks: &'a BTreeSet<String>,
    known_crates: &'a BTreeSet<String>,
    /// Crates on the crate map that don't exist yet, by crate name (`-` written `_`).
    planned: &'a BTreeSet<String>,
    tests: &'a TestList,
    /// Lints the root `[workspace.lints]` sets above `allow`: rustc's by name, any other
    /// tool's (`clippy`, `rustdoc`) as `<tool>::<name>`.
    lints: &'a BTreeSet<String>,
    /// `deny.toml`'s top-level tables.
    deny_sections: &'a BTreeSet<String>,
}

/// The lints the root `Cargo.toml` sets above `allow` in `[workspace.lints]`, as
/// `lint:` entries name them (docs/process/docs.md#rules).
fn workspace_lints(root: &Path) -> BTreeSet<String> {
    let Some(table) = read_toml(&root.join("Cargo.toml")) else {
        return BTreeSet::new();
    };
    let Some(lints) = table
        .get("workspace")
        .and_then(|w| w.get("lints"))
        .and_then(toml::Value::as_table)
    else {
        return BTreeSet::new();
    };
    let mut out = BTreeSet::new();
    for (tool, set) in lints {
        let Some(set) = set.as_table() else { continue };
        for (name, level) in set {
            // A level is a string, or a table with `level` (and `priority`).
            let level = level
                .as_str()
                .or_else(|| level.get("level").and_then(toml::Value::as_str));
            if level.is_some_and(|l| l != "allow") {
                out.insert(if tool == "rust" {
                    name.clone()
                } else {
                    format!("{tool}::{name}")
                });
            }
        }
    }
    out
}

/// `deny.toml`'s top-level tables, as `deny:` entries name them (docs/process/docs.md#rules).
fn deny_sections(root: &Path) -> BTreeSet<String> {
    read_toml(&root.join("deny.toml")).map_or_else(BTreeSet::new, |t| {
        t.iter()
            .filter(|(_, v)| v.is_table())
            .map(|(k, _)| k.clone())
            .collect()
    })
}

fn read_toml(path: &Path) -> Option<toml::Table> {
    std::fs::read_to_string(path).ok()?.parse().ok()
}

fn check_rule_meta(
    doc: &Doc,
    line: usize,
    id: &str,
    meta: &toml::Table,
    refs: &RuleRefs<'_>,
    out: &mut Vec<Diag>,
) {
    let RuleRefs {
        ci_checks,
        known_crates,
        planned,
        tests,
        lints,
        deny_sections,
    } = refs;
    for k in meta.keys() {
        if !RULE_KEYS.contains(&k.as_str()) {
            out.push(diag(
                &doc.path,
                line,
                format!("rule `{id}`: unknown key `{k}`"),
            ));
        }
    }
    match meta.get("status").and_then(|v| v.as_str()) {
        Some("active" | "retired") => {}
        other => out.push(diag(
            &doc.path,
            line,
            format!("rule `{id}`: status must be `active` or `retired`, got {other:?}"),
        )),
    }
    // `applies_to` may name paths that don't exist yet, but must be valid globs.
    for g in string_array(meta, "applies_to", doc, line, out) {
        if let Err(e) = globset::Glob::new(&g) {
            out.push(diag(
                &doc.path,
                line,
                format!("rule `{id}`: invalid `applies_to` glob `{g}`: {e}"),
            ));
        }
        // An unknown crate name is probably a typo: it would silently govern nothing.
        if let Some(name) = crates::glob_crate(&g)
            && !known_crates.contains(name)
        {
            out.push(Diag {
                warning: true,
                ..diag(
                    &doc.path,
                    line,
                    format!(
                        "rule `{id}`: `applies_to` names crate `{name}`, which neither exists \
                         nor appears in the crate map of docs/ARCHITECTURE.md (typo?)"
                    ),
                )
            });
        }
    }
    for e in string_array(meta, "enforced_by", doc, line, out) {
        let ok = match e.split_once(':') {
            Some(("ci", name)) => ci_checks.contains(name),
            Some(("lint", name)) => {
                if !lints.contains(name) {
                    out.push(diag(
                        &doc.path,
                        line,
                        format!(
                            "rule `{id}`: `enforced_by` entry `{e}`: `{name}` is not set above \
                             `allow` in the root Cargo.toml's `[workspace.lints]`"
                        ),
                    ));
                }
                true
            }
            Some(("deny", section)) => {
                if !deny_sections.contains(section) {
                    out.push(diag(
                        &doc.path,
                        line,
                        format!(
                            "rule `{id}`: `enforced_by` entry `{e}`: deny.toml has no \
                             `[{section}]` section"
                        ),
                    ));
                }
                true
            }
            Some(("test", path)) => {
                if let Some(msg) = check_test_entry(path, planned, tests) {
                    out.push(diag(&doc.path, line, format!("rule `{id}`: {msg}")));
                }
                true
            }
            None => e == "review" || e == "human",
            _ => false,
        };
        if !ok {
            out.push(diag(
                &doc.path,
                line,
                format!("rule `{id}`: invalid `enforced_by` entry `{e}`"),
            ));
        }
    }
}

/// The workspace's tests, read from every crate's source.
fn test_list(repo: &Repo<'_>) -> TestList {
    let crates: Vec<(String, String)> = crates::crates(repo.files)
        .into_iter()
        .map(|(dir, _)| {
            let name = read_toml(&repo.root.join(dir).join("Cargo.toml"))
                .and_then(|t| t.get("package")?.get("name")?.as_str().map(str::to_owned))
                .unwrap_or_else(|| dir.rsplit('/').next().unwrap_or(dir).to_owned());
            (dir.to_owned(), name)
        })
        .collect();
    TestList::read(repo.root, &crates, repo.files)
}

/// Checks a `test:<path>` entry: `<path>` must name a test, or a module holding one, in
/// the crate or integration test target its first segment names. A crate on the crate map
/// that doesn't exist yet makes the entry pending, which passes.
fn check_test_entry(path: &str, planned: &BTreeSet<String>, tests: &TestList) -> Option<String> {
    match tests.resolve(path) {
        Resolved::Found => None,
        Resolved::NoTest => Some(format!(
            "`enforced_by` entry `test:{path}` names no test, or module of tests, in its \
             crate or target"
        )),
        Resolved::NoTarget => {
            let first = path.split("::").next().unwrap_or(path);
            (!planned.contains(first)).then(|| {
                format!(
                    "`enforced_by` entry `test:{path}`: `{first}` is neither an existing crate \
                     (by package name), a crate on the crate map that doesn't exist yet, nor \
                     an integration test target"
                )
            })
        }
    }
}

fn string_array(
    meta: &toml::Table,
    key: &str,
    doc: &Doc,
    line: usize,
    out: &mut Vec<Diag>,
) -> Vec<String> {
    match meta.get(key) {
        None => Vec::new(),
        Some(v) => match v.as_array() {
            Some(a) if a.iter().all(toml::Value::is_str) => a
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect(),
            _ => {
                out.push(diag(
                    &doc.path,
                    line,
                    format!("`{key}` must be an array of strings"),
                ));
                Vec::new()
            }
        },
    }
}

/// A link into the repository must name a file that exists and, in a doc, an anchor it
/// has. External URLs are not checked.
fn check_link(
    repo: &Repo<'_>,
    doc: &Doc,
    dest: &str,
    line: usize,
    by_path: &BTreeMap<&str, &Doc>,
    out: &mut Vec<Diag>,
) {
    if dest.contains("://") || dest.starts_with("mailto:") {
        return;
    }
    let (file, frag) = dest.split_once('#').unwrap_or((dest, ""));
    let target_path = if file.is_empty() {
        doc.path.clone()
    } else {
        let base = Path::new(&doc.path).parent().unwrap_or(Path::new(""));
        match normalize(&base.join(file)) {
            Some(p) => p,
            None => {
                let msg = format!("`{dest}` escapes the repository");
                out.push(soft(LINK, &doc.path, line, &msg));
                return;
            }
        }
    };
    if !repo.root.join(&target_path).exists() {
        let msg = format!("`{dest}`: `{target_path}` does not exist");
        out.push(soft(LINK, &doc.path, line, &msg));
        return;
    }
    let Some(target) = by_path.get(target_path.as_str()) else {
        return;
    };
    if !frag.is_empty() && !target.has_anchor(frag) {
        let msg = format!("`{dest}`: no anchor `{frag}` in {target_path}");
        out.push(soft(LINK, &doc.path, line, &msg));
    }
}

/// The budget of `path` in `budgets`: the first glob that matches it.
fn budget_of(path: &str, budgets: &[(&str, usize)]) -> Option<usize> {
    budgets.iter().find_map(|(glob, lines)| {
        let glob = globset::GlobBuilder::new(glob)
            .literal_separator(true)
            .build()
            .ok()?;
        glob.compile_matcher().is_match(path).then_some(*lines)
    })
}

/// R-DOC-013: a doc stays within its line budget, and no line outside tables, code,
/// links and metadata blocks runs past [`MAX_LINE`] characters.
fn check_budget(doc: &Doc, out: &mut Vec<Diag>) {
    let lines: Vec<&str> = doc.text.lines().collect();
    if let Some(budget) = budget_of(&doc.path, BUDGETS)
        && lines.len() > budget
    {
        let msg = format!("{} lines, over its budget of {budget}", lines.len());
        out.push(soft(BUDGET, &doc.path, 1, &msg));
    }
    let open = super::generate::outside_fences(&lines);
    let mut metadata = false;
    for (i, l) in lines.iter().enumerate() {
        // A `@rule` block's arrays can't wrap.
        metadata = (metadata || l.starts_with("<!-- @")) && l.trim() != "-->";
        let exempt = !open[i] || metadata || l.trim_start().starts_with('|') || l.contains("](");
        if !exempt && l.chars().count() > MAX_LINE {
            let msg = format!("line longer than {MAX_LINE} characters");
            out.push(soft(BUDGET, &doc.path, i + 1, &msg));
        }
    }
}

/// The history markers on one line (R-DOC-005): a decision-record number (`ADR-` and
/// digits) and a pull request or issue number in parentheses (`(#123)`).
fn history_markers(line: &str) -> Vec<&str> {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let mut found = Vec::new();
    for (i, _) in line.match_indices("ADR-") {
        let n = digits(&line[i + 4..]);
        if n > 0 {
            found.push(&line[i..i + 4 + n]);
        }
    }
    for (i, _) in line.match_indices("(#") {
        let n = digits(&line[i + 2..]);
        if n > 0 && line[i + 2 + n..].starts_with(')') {
            found.push(&line[i..i + 3 + n]);
        }
    }
    found
}

fn check_history(doc: &Doc, out: &mut Vec<Diag>) {
    for (i, l) in doc.text.lines().enumerate() {
        if let Some(first) = history_markers(l).first() {
            let msg = format!("`{first}`: docs describe the current state, not how it came to be");
            out.push(soft(HISTORY, &doc.path, i + 1, &msg));
        }
    }
}

/// Resolves `.` and `..` lexically; `None` if the path escapes the root.
pub(crate) fn normalize(p: &Path) -> Option<String> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            other => out.push(other),
        }
    }
    Some(out.to_string_lossy().replace('\\', "/"))
}

/// Validates `docs/facts.toml` (including file-sourced values); returns id → value.
fn check_facts_registry(repo: &Repo<'_>, out: &mut Vec<Diag>) -> BTreeMap<String, String> {
    const P: &str = "docs/facts.toml";
    let mut facts = BTreeMap::new();
    let Some(entries) = repo.facts.get("fact").and_then(|v| v.as_array()) else {
        out.push(diag(P, 1, "expected `[[fact]]` entries".into()));
        return facts;
    };
    for f in entries {
        let (Some(id), Some(value)) = (
            f.get("id").and_then(|v| v.as_str()),
            f.get("value").and_then(|v| v.as_str()),
        ) else {
            out.push(diag(
                P,
                1,
                "every fact needs string `id` and `value`".into(),
            ));
            continue;
        };
        if facts.insert(id.to_owned(), value.to_owned()).is_some() {
            out.push(diag(P, 1, format!("duplicate fact `{id}`")));
        }
        if f.get("check").and_then(|v| v.as_str()) != Some("file") {
            continue;
        }
        let src = f.get("source").and_then(|v| v.as_table());
        let file = src.and_then(|s| s.get("file")).and_then(|v| v.as_str());
        let key = src.and_then(|s| s.get("key")).and_then(|v| v.as_str());
        let (Some(file), Some(key)) = (file, key) else {
            out.push(diag(
                P,
                1,
                format!("fact `{id}`: file facts need `source.file` and `source.key`"),
            ));
            continue;
        };
        let actual = std::fs::read_to_string(repo.root.join(file))
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .and_then(|t| lookup(&t, key).map(str::to_owned));
        if actual.as_deref() != Some(value) {
            out.push(diag(
                P,
                1,
                format!("fact `{id}` is `{value}` but {file} `{key}` is {actual:?}"),
            ));
        }
    }
    facts
}

fn lookup<'t>(t: &'t toml::Table, dotted: &str) -> Option<&'t str> {
    let mut parts = dotted.split('.');
    let mut cur = t.get(parts.next()?)?;
    for p in parts {
        cur = cur.as_table()?.get(p)?;
    }
    cur.as_str()
}

/// The CI check names from the R-GIT-003 table in docs/RULES.md.
pub(crate) fn ci_check_names(rules_md: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Some(start) = rules_md.find("<a id=\"R-GIT-003\"></a>") else {
        return names;
    };
    let mut in_table = false;
    for line in rules_md[start..].lines() {
        if line.starts_with('|') {
            in_table = true;
            if let Some(name) = line.strip_prefix("| `").and_then(|r| r.split('`').next()) {
                names.insert(name.to_owned());
            }
        } else if in_table {
            break;
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_markers_are_refused() {
        let markers = |text: &str| {
            let doc = super::super::parse::parse("T.md", text, &mut Vec::new());
            let mut out = Vec::new();
            check_conflict_markers(&doc, &mut out);
            out.iter().map(|d| d.line).collect::<Vec<_>>()
        };
        let text = "# T\n\n<<<<<<< HEAD\nours\n||||||| base\nbase\n=======\ntheirs\n>>>>>>> origin/wave/m1-2\n";
        assert_eq!(markers(text), vec![3, 5, 7, 9]);
        assert_eq!(markers("<<<<<<<\n=======\n>>>>>>>\n"), vec![1, 2, 3]);
        // A setext underline, and look-alikes that aren't markers, pass.
        assert!(markers("Title\n=======\n\ntext\n").is_empty());
        assert!(markers("a <<<<<<< b\n<<<<<<<< x\n>>>>>>>y\n `=======`\n").is_empty());
    }

    #[test]
    fn ci_names_come_from_the_rgit003_table() {
        let md = "x\n<a id=\"R-GIT-003\"></a>\n### R-GIT-003\n\n| Check | Runs |\n|---|---|\n| `fmt` | x |\n| `docs` | y |\n\nafter\n| `not` | z |\n";
        let names = ci_check_names(md);
        assert_eq!(names.into_iter().collect::<Vec<_>>(), vec!["docs", "fmt"]);
    }

    #[test]
    fn normalize_resolves_dots_and_rejects_escape() {
        assert_eq!(
            normalize(Path::new("docs/../README.md")).as_deref(),
            Some("README.md")
        );
        assert_eq!(
            normalize(Path::new("docs/./adr/x.md")).as_deref(),
            Some("docs/adr/x.md")
        );
        assert_eq!(normalize(Path::new("../outside.md")), None);
    }

    #[test]
    fn dotted_lookup() {
        let t: toml::Table = "[toolchain]\nchannel = \"1.97.0\"\n".parse().unwrap();
        assert_eq!(lookup(&t, "toolchain.channel"), Some("1.97.0"));
        assert_eq!(lookup(&t, "toolchain.nope"), None);
    }

    #[test]
    fn history_markers_are_found() {
        assert_eq!(
            history_markers("see ADR-0016 and (#12)"),
            ["ADR-0016", "(#12)"]
        );
        assert_eq!(
            history_markers("an ADR- alone, (#x), #12 and (# 3)"),
            [""; 0]
        );
    }

    #[test]
    fn the_first_matching_budget_applies() {
        let b = &[
            ("crates/big/README.md", 300),
            ("{crates,apps}/*/README.md", 150),
        ];
        assert_eq!(budget_of("crates/big/README.md", b), Some(300));
        assert_eq!(budget_of("apps/x/README.md", b), Some(150));
        assert_eq!(budget_of("crates/x/tests/README.md", b), None);
        assert_eq!(budget_of("docs/GUIDE.md", b), None);
    }

    #[test]
    fn budgets_count_lines_and_spare_tables_code_and_links() {
        let long = "x".repeat(MAX_LINE + 1);
        let text = format!(
            "{long}\n| {long} |\n```\n{long}\n```\n[a](b.md) {long}\n<!-- @rule\n{long}\n-->\n"
        );
        let doc = super::super::parse::parse("docs/x.md", &text, &mut Vec::new());
        let mut out = Vec::new();
        check_budget(&doc, &mut out);
        assert_eq!(out.iter().map(|d| d.line).collect::<Vec<_>>(), [1]);
        assert!(out[0].msg.starts_with(BUDGET));

        let doc = super::super::parse::parse("CLAUDE.md", &"line\n".repeat(121), &mut Vec::new());
        let mut out = Vec::new();
        check_budget(&doc, &mut out);
        assert!(out[0].msg.contains("121 lines"), "{out:?}");
    }
}
