//! The `crate-map` block in `docs/ARCHITECTURE.md` (docs/process/docs.md#generated): one
//! row per crate under `crates/` or `apps/`, with its layer, a link to its README, its
//! `summary` and whether it may use `unsafe`, all read from its manifest's
//! `[package.metadata.jstream]`. `docs generate` writes it and `docs check` reports drift.
//! A doc without the block is left alone. A manifest without the metadata is skipped here:
//! `cargo xtask lint-deps` fails it (R-ARCH-005).

use std::fmt::Write as _;

use super::generate::{begin, end, escape, join, outside_fences};
use super::parse::{Diag, Doc};

/// The doc that carries the block.
pub(crate) const TARGET: &str = "docs/ARCHITECTURE.md";
/// The name of the generated block.
pub(crate) const BLOCK: &str = "crate-map";

/// One crate's row.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Entry {
    pub(crate) layer: i64,
    pub(crate) name: String,
    pub(crate) dir: String,
    pub(crate) summary: String,
    pub(crate) unsafe_allowed: bool,
    pub(crate) readme: bool,
}

/// The crates on the map: every tracked `Cargo.toml` under `crates/` or `apps/` whose
/// `[package.metadata.jstream]` has a `layer` and a `summary`, sorted by layer then name.
/// `read` returns a tracked file's text.
pub(crate) fn entries(files: &[String], read: impl Fn(&str) -> Option<String>) -> Vec<Entry> {
    let mut out: Vec<Entry> = files
        .iter()
        .filter(|p| p.starts_with("crates/") || p.starts_with("apps/"))
        .filter_map(|p| p.strip_suffix("/Cargo.toml"))
        .filter_map(|dir| {
            let manifest: toml::Table = read(&format!("{dir}/Cargo.toml"))?.parse().ok()?;
            let package = manifest.get("package")?;
            let meta = package.get("metadata")?.get("jstream")?;
            let readme = format!("{dir}/README.md");
            Some(Entry {
                layer: meta.get("layer")?.as_integer()?,
                name: package.get("name")?.as_str()?.to_owned(),
                dir: dir.to_owned(),
                summary: meta.get("summary")?.as_str()?.trim().to_owned(),
                unsafe_allowed: meta
                    .get("unsafe_allowed")
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(false),
                readme: files.binary_search(&readme).is_ok(),
            })
        })
        .collect();
    out.sort();
    out
}

/// The inside of the block: a table of `entries`, with links relative to [`TARGET`].
pub(crate) fn render(entries: &[Entry]) -> String {
    let mut out = String::from("| Layer | Crate | What it is | `unsafe` |\n|---|---|---|---|\n");
    for e in entries {
        let name = if e.readme {
            format!("[`{}`](../{}/README.md)", e.name, e.dir)
        } else {
            format!("`{}`", e.name)
        };
        let _ = writeln!(
            out,
            "| {} | {name} | {} | {} |",
            e.layer,
            escape(&e.summary),
            if e.unsafe_allowed { "**yes**" } else { "no" }
        );
    }
    out
}

/// `doc`'s text with the inside of its `name` block replaced by `body`, and the 1-based
/// line of the begin marker.
fn with_block(doc: &Doc, name: &str, body: &str) -> Result<(String, usize), String> {
    let lines: Vec<&str> = doc.text.lines().collect();
    let open = outside_fences(&lines);
    let (b, e) = (begin(name), end(name));
    let start = (0..lines.len())
        .find(|&k| open[k] && lines[k].trim_end() == b)
        .ok_or_else(|| format!("no `{b}` line to generate the `{name}` block into"))?;
    let stop = (start + 1..lines.len())
        .find(|&k| lines[k].trim_end() == e)
        .ok_or_else(|| format!("the `{name}` block is not closed by `{e}`"))?;
    let mut out: Vec<&str> = lines[..=start].to_vec();
    out.extend(body.lines());
    out.extend(&lines[stop..]);
    Ok((join(&out, &doc.text), start + 1))
}

/// The new text of [`TARGET`] when its block is out of date: `(path, 1-based line of the
/// block, text)`; and the problems that stopped it.
pub(crate) fn generate(
    docs: &[Doc],
    entries: &[Entry],
) -> (Option<(String, usize, String)>, Vec<Diag>) {
    let Some(doc) = docs.iter().find(|d| d.path == TARGET) else {
        return (None, Vec::new());
    };
    let lines: Vec<&str> = doc.text.lines().collect();
    let open = outside_fences(&lines);
    let b = begin(BLOCK);
    let Some(block_line) = (0..lines.len()).find(|&k| open[k] && lines[k].trim_end() == b) else {
        return (None, Vec::new());
    };
    match with_block(doc, BLOCK, &render(entries)) {
        Ok((new, _)) if new == doc.text => (None, Vec::new()),
        Ok((new, line)) => (Some((TARGET.to_owned(), line, new)), Vec::new()),
        Err(msg) => (
            None,
            vec![Diag {
                path: TARGET.to_owned(),
                line: block_line + 1,
                msg,
                warning: false,
            }],
        ),
    }
}

/// Drift diagnostics for `docs check` (R-DOC-006).
pub(crate) fn check(docs: &[Doc], entries: &[Entry]) -> Vec<Diag> {
    let (file, mut out) = generate(docs, entries);
    if let Some((path, line, _)) = file {
        out.push(Diag {
            path,
            line,
            msg: format!(
                "the generated `{BLOCK}` block is out of date with the crates' manifests: run `cargo xtask docs generate` (R-DOC-006)"
            ),
            warning: false,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::parse::parse;

    fn manifest(name: &str, layer: i64, summary: &str, unsafe_allowed: bool) -> String {
        format!(
            "[package]\nname = \"{name}\"\n\n[package.metadata.jstream]\nlayer = {layer}\n\
             summary = \"{summary}\"\nunsafe_allowed = {unsafe_allowed}\n"
        )
    }

    fn fixture() -> (Vec<String>, impl Fn(&str) -> Option<String>) {
        let files: Vec<String> = [
            "apps/jstream-app/Cargo.toml",
            "crates/jstream-a/Cargo.toml",
            "crates/jstream-a/README.md",
            "crates/jstream-b/Cargo.toml",
            "crates/jstream-b/README.md",
            "crates/jstream-bare/Cargo.toml",
            "xtask/Cargo.toml",
        ]
        .map(str::to_owned)
        .to_vec();
        let read = |p: &str| match p {
            "apps/jstream-app/Cargo.toml" => Some(manifest("jstream-app", 6, "The app", false)),
            "crates/jstream-a/Cargo.toml" => Some(manifest("jstream-a", 2, "A | pipe", true)),
            "crates/jstream-b/Cargo.toml" => Some(manifest("jstream-b", 0, "B", false)),
            "crates/jstream-bare/Cargo.toml" => Some("[package]\nname = \"bare\"\n".to_owned()),
            "xtask/Cargo.toml" => Some(manifest("xtask", 99, "Tools", false)),
            _ => None,
        };
        (files, read)
    }

    #[test]
    fn rows_come_from_the_manifests_in_layer_order() {
        let (files, read) = fixture();
        let table = render(&entries(&files, read));
        assert_eq!(
            table,
            "| Layer | Crate | What it is | `unsafe` |\n|---|---|---|---|\n\
             | 0 | [`jstream-b`](../crates/jstream-b/README.md) | B | no |\n\
             | 2 | [`jstream-a`](../crates/jstream-a/README.md) | A \\| pipe | **yes** |\n\
             | 6 | `jstream-app` | The app | no |\n"
        );
    }

    #[test]
    fn the_block_is_generated_and_drift_is_reported() {
        let (files, read) = fixture();
        let e = entries(&files, read);
        let text = "# Architecture\n\n<!-- @generated begin crate-map -->\nold\n<!-- @generated end crate-map -->\n\nAfter.\n";
        let doc = parse(TARGET, text, &mut Vec::new());
        let msgs: Vec<String> = check(std::slice::from_ref(&doc), &e)
            .into_iter()
            .map(|d| format!("{}:{}", d.line, d.msg))
            .collect();
        assert_eq!(
            msgs,
            [
                "3:the generated `crate-map` block is out of date with the crates' manifests: run `cargo xtask docs generate` (R-DOC-006)"
            ]
        );
        let (file, problems) = generate(std::slice::from_ref(&doc), &e);
        assert!(problems.is_empty(), "{problems:?}");
        let (_, _, new) = file.expect("invariant: the block changes");
        assert!(
            new.ends_with("| no |\n<!-- @generated end crate-map -->\n\nAfter.\n"),
            "{new}"
        );
        let again = parse(TARGET, &new, &mut Vec::new());
        assert!(check(&[again], &e).is_empty());
    }

    #[test]
    fn a_doc_without_the_block_is_left_alone() {
        let doc = parse(TARGET, "# Architecture\n", &mut Vec::new());
        assert!(check(&[doc], &[]).is_empty());
        assert!(check(&[], &[]).is_empty());
    }
}
