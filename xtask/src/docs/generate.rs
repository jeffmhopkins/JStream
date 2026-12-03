//! What the generated blocks share (docs/process/docs.md#generated): the lines that open
//! and close a block, and the text helpers their generators use. The blocks themselves
//! are written in `reference.rs` and `crate_map.rs`.

use super::parse::Diag;

/// The line that opens a generated block.
pub(crate) fn begin(name: &str) -> String {
    format!("<!-- @generated begin {name} -->")
}

/// The line that closes a generated block.
pub(crate) fn end(name: &str) -> String {
    format!("<!-- @generated end {name} -->")
}

/// Text that is safe inside a Markdown link label or table cell.
pub(crate) fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('|', "\\|")
}

/// Lines of `text` that are not inside a fenced code block, as 0-based indices.
pub(crate) fn outside_fences(lines: &[&str]) -> Vec<bool> {
    let mut fence: Option<&str> = None;
    lines
        .iter()
        .map(|l| {
            let t = l.trim_start();
            if let Some(f) = fence {
                if t.starts_with(f) {
                    fence = None;
                }
                return false;
            }
            if t.starts_with("```") || t.starts_with("~~~") {
                fence = Some(&t[..3]);
                return false;
            }
            true
        })
        .collect()
}

/// Joins lines, keeping `like`'s final newline.
pub(crate) fn join(lines: &[&str], like: &str) -> String {
    let mut out = lines.join("\n");
    if like.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// What the generator would write.
pub(crate) struct Generated {
    /// Every file whose generated text differs from what is committed: its path, the
    /// 1-based line to report drift at (`None`: not a tracked doc yet), and the new text.
    pub(crate) files: Vec<(String, Option<usize>, String)>,
    /// Problems that stop a file from being generated.
    pub(crate) problems: Vec<Diag>,
}
