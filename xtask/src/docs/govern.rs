//! `cargo xtask docs for <path>`: the rules whose `applies_to` match a file, and the
//! README of the crate that owns it. The path need not be tracked yet, so it works for
//! files about to be created.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::crates::{crates, owner};
use super::parse::Doc;

/// What governs one path.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Governing {
    /// Rules, as `(path#id, heading)`.
    pub(crate) rules: BTreeSet<(String, String)>,
    /// The owning crate's README, when it has one.
    pub(crate) readme: Option<String>,
}

/// Whether any of a rule's `applies_to` globs matches `path`. Invalid globs never match;
/// `docs check` reports them.
fn applies(meta: &toml::Table, path: &str) -> bool {
    meta.get("applies_to")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .filter_map(|g| globset::Glob::new(g).ok())
        .any(|g| g.compile_matcher().is_match(path))
}

/// Computes what governs `path`, given the parsed docs and the tracked files.
pub(crate) fn governing(docs: &[Doc], files: &[String], path: &str) -> Governing {
    let mut g = Governing::default();
    for doc in docs {
        let lines: Vec<&str> = doc.text.lines().collect();
        for r in &doc.rules {
            let Some(meta) = &r.meta else { continue };
            let retired = meta.get("status").and_then(toml::Value::as_str) == Some("retired");
            if !retired && applies(meta, path) {
                let heading = lines
                    .get(r.line.wrapping_sub(1))
                    .map_or("", |l| l.trim_start_matches('#').trim());
                g.rules
                    .insert((format!("{}#{}", doc.path, r.id), heading.to_owned()));
            }
        }
    }
    let crates = crates(files);
    let dirs: Vec<&str> = crates.iter().map(|(d, _)| *d).collect();
    g.readme = owner(path, &dirs)
        .map(|d| format!("{d}/README.md"))
        .filter(|r| files.contains(r));
    g
}

/// Renders the report printed by `docs for`.
pub(crate) fn render(path: &str, g: &Governing) -> String {
    let mut out = format!("What governs {path}:\n\nRules (applies_to):\n");
    if g.rules.is_empty() {
        out.push_str("  (none)\n");
    }
    for (r, heading) in &g.rules {
        let _ = writeln!(out, "  {r}  ({heading})");
    }
    out.push_str("\nCrate README:\n");
    match &g.readme {
        Some(r) => {
            let _ = writeln!(out, "  {r}");
        }
        None => out.push_str("  (none)\n"),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::parse::parse;

    #[test]
    fn lists_matching_active_rules_and_the_crate_readme() {
        let rules = "<a id=\"R-A-001\"></a>\n### R-A-001: One\n<!-- @rule\nstatus = \"active\"\napplies_to = [\"crates/a/**\"]\n-->\n\n<a id=\"R-A-002\"></a>\n### R-A-002: Two\n<!-- @rule\nstatus = \"retired\"\napplies_to = [\"**\"]\n-->\n\n<a id=\"R-A-003\"></a>\n### R-A-003: Three\n<!-- @rule\nstatus = \"active\"\napplies_to = [\"apps/**\"]\n-->\n";
        let docs = [parse("docs/RULES.md", rules, &mut Vec::new())];
        let files: Vec<String> = [
            "crates/a/Cargo.toml",
            "crates/a/README.md",
            "crates/a/src/lib.rs",
        ]
        .map(str::to_owned)
        .to_vec();
        let g = governing(&docs, &files, "crates/a/src/new.rs");
        let ids: Vec<&str> = g.rules.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(ids, ["docs/RULES.md#R-A-001"]);
        assert_eq!(g.readme.as_deref(), Some("crates/a/README.md"));
        let text = render("crates/a/src/new.rs", &g);
        assert!(text.contains("R-A-001: One"), "{text}");
        assert_eq!(governing(&docs, &files, "docs/x.md"), Governing::default());
    }
}
