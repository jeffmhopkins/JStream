//! The `crate-map` block in `docs/ARCHITECTURE.md` (docs/process/docs.md#generated): one
//! row per crate under `crates/` or `apps/`, with its layer, a link to its README, its
//! `description` and whether it may use `unsafe`, from the rows the crates reference page
//! is built from ([`reference::crate_rows`]). `docs generate` writes it and `docs check`
//! reports drift. A doc without the block is left alone.

use std::fmt::Write as _;
use std::path::Path;

use super::generate::{begin, end, escape, join, outside_fences};
use super::parse::{Diag, Doc};
use super::reference::{self, CrateRow};

/// The doc that carries the block.
pub(crate) const TARGET: &str = "docs/ARCHITECTURE.md";
/// The name of the generated block.
pub(crate) const BLOCK: &str = "crate-map";

/// The inside of the block: the rows under `crates/` and `apps/`, by layer then name,
/// with links relative to [`TARGET`].
pub(crate) fn render(rows: &[CrateRow]) -> String {
    let mut rows: Vec<&CrateRow> = rows
        .iter()
        .filter(|r| r.dir.starts_with("crates/") || r.dir.starts_with("apps/"))
        .collect();
    rows.sort();
    let mut out = String::from("| Layer | Crate | What it is | `unsafe` |\n|---|---|---|---|\n");
    for r in rows {
        let name = if r.readme {
            format!("[`{}`](../{}/README.md)", r.name, r.dir)
        } else {
            format!("`{}`", r.name)
        };
        let _ = writeln!(
            out,
            "| {} | {name} | {} | {} |",
            r.layer,
            escape(&reference::unlink(&r.description)),
            if r.unsafe_allowed { "**yes**" } else { "no" }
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
    root: &Path,
    files: &[String],
    docs: &[Doc],
) -> (Option<(String, usize, String)>, Vec<Diag>) {
    let Some(doc) = docs.iter().find(|d| d.path == TARGET) else {
        return (None, Vec::new());
    };
    let problem = |line: usize, msg: String| Diag {
        path: TARGET.to_owned(),
        line,
        msg,
        warning: false,
    };
    let lines: Vec<&str> = doc.text.lines().collect();
    let open = outside_fences(&lines);
    let b = begin(BLOCK);
    let Some(block_line) = (0..lines.len()).find(|&k| open[k] && lines[k].trim_end() == b) else {
        return (None, Vec::new());
    };
    let rows = match reference::crate_rows(root, files) {
        Ok(rows) => rows,
        Err(msg) => {
            let msg = format!("cannot generate the `{BLOCK}` block: {msg}");
            return (None, vec![problem(block_line + 1, msg)]);
        }
    };
    with_rows(doc, block_line, &rows)
}

/// [`generate`] for `doc` with `rows` already read.
fn with_rows(
    doc: &Doc,
    block_line: usize,
    rows: &[CrateRow],
) -> (Option<(String, usize, String)>, Vec<Diag>) {
    match with_block(doc, BLOCK, &render(rows)) {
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
pub(crate) fn check(root: &Path, files: &[String], docs: &[Doc]) -> Vec<Diag> {
    let (file, mut out) = generate(root, files, docs);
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

    fn row(
        layer: i64,
        dir: &str,
        description: &str,
        unsafe_allowed: bool,
        readme: bool,
    ) -> CrateRow {
        CrateRow {
            layer,
            name: dir.rsplit('/').next().unwrap_or(dir).to_owned(),
            dir: dir.to_owned(),
            description: description.to_owned(),
            unsafe_allowed,
            readme,
        }
    }

    fn rows() -> Vec<CrateRow> {
        vec![
            row(6, "apps/jstream-app", "The app.", false, false),
            row(2, "crates/jstream-a", "A | pipe, see [`T`].", true, true),
            row(0, "crates/jstream-b", "B.", false, true),
            row(99, "xtask", "Tools.", false, false),
        ]
    }

    #[test]
    fn rows_are_crates_and_apps_in_layer_order() {
        assert_eq!(
            render(&rows()),
            "| Layer | Crate | What it is | `unsafe` |\n|---|---|---|---|\n\
             | 0 | [`jstream-b`](../crates/jstream-b/README.md) | B. | no |\n\
             | 2 | [`jstream-a`](../crates/jstream-a/README.md) | A \\| pipe, see `T`. | **yes** |\n\
             | 6 | `jstream-app` | The app. | no |\n"
        );
    }

    #[test]
    fn the_block_is_generated_and_regenerating_changes_nothing() {
        let text = "# Architecture\n\n<!-- @generated begin crate-map -->\nold\n<!-- @generated end crate-map -->\n\nAfter.\n";
        let doc = parse(TARGET, text, &mut Vec::new());
        let (file, problems) = with_rows(&doc, 2, &rows());
        assert!(problems.is_empty(), "{problems:?}");
        let (path, line, new) = file.expect("invariant: the block changes");
        assert_eq!((path.as_str(), line), (TARGET, 3));
        assert!(
            new.ends_with("| no |\n<!-- @generated end crate-map -->\n\nAfter.\n"),
            "{new}"
        );
        let again = parse(TARGET, &new, &mut Vec::new());
        assert_eq!(with_rows(&again, 2, &rows()), (None, Vec::new()));
    }

    #[test]
    fn an_unclosed_block_is_reported() {
        let text = "# Architecture\n\n<!-- @generated begin crate-map -->\nold\n";
        let doc = parse(TARGET, text, &mut Vec::new());
        let (file, problems) = with_rows(&doc, 2, &rows());
        assert!(file.is_none());
        assert_eq!(
            problems.iter().map(|d| d.msg.as_str()).collect::<Vec<_>>(),
            ["the `crate-map` block is not closed by `<!-- @generated end crate-map -->`"]
        );
    }

    #[test]
    fn a_doc_without_the_block_is_left_alone() {
        let doc = parse(TARGET, "# Architecture\n", &mut Vec::new());
        let root = Path::new(".");
        assert_eq!(generate(root, &[], &[doc]), (None, Vec::new()));
        assert_eq!(generate(root, &[], &[]), (None, Vec::new()));
    }
}
