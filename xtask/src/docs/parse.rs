//! Parses one Markdown doc into its anchors, sections, rules, links and fact markers
//! (docs/process/docs.md). Structure is scanned line by line; links come from a CommonMark
//! parser so that text inside code spans and fenced blocks is never mistaken for a
//! reference.
//!
//! Decision records under `docs/adr/` still open with an `@doc` metadata block, which
//! their generated status banner and index read. No other doc carries metadata; the
//! `@rule` block under each rule in `docs/RULES.md` is the one exception.

use pulldown_cmark::{Event, Parser, Tag};

/// A problem found in a doc, reported as `path:line: message`. Warnings are reported but
/// never fail the check.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Diag {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) msg: String,
    pub(crate) warning: bool,
}

/// A `##` section.
#[derive(Debug)]
pub(crate) struct Section {
    /// The id of the `<a id>` line above the heading, or else the heading's slug.
    pub(crate) anchor: String,
    /// 1-based line of the heading.
    pub(crate) line: usize,
    /// 0-based line range of the section body: after its heading, up to (not including)
    /// the next section's heading or anchor line, or the end of the file.
    pub(crate) body: (usize, usize),
}

/// A `### R-…` rule with its `@rule` metadata.
#[derive(Debug)]
pub(crate) struct Rule {
    pub(crate) id: String,
    pub(crate) line: usize,
    pub(crate) meta: Option<toml::Table>,
}

/// A Markdown link destination, outside code.
#[derive(Debug)]
pub(crate) struct Link {
    pub(crate) dest: String,
    pub(crate) line: usize,
}

/// A `value<!--fact:id-->` marker: the fact id and the text on its line before the marker.
#[derive(Debug)]
pub(crate) struct FactRef {
    pub(crate) id: String,
    pub(crate) before: String,
    pub(crate) line: usize,
}

/// One parsed doc.
#[derive(Debug)]
pub(crate) struct Doc {
    pub(crate) path: String,
    /// The `@doc` block of a decision record; `None` for every other doc.
    pub(crate) meta: Option<toml::Table>,
    /// Explicit `<a id="…"></a>` anchors, with their 1-based line.
    pub(crate) anchors: Vec<(String, usize)>,
    /// The slug of every heading, as GitHub renders it.
    pub(crate) slugs: Vec<String>,
    pub(crate) sections: Vec<Section>,
    pub(crate) rules: Vec<Rule>,
    pub(crate) links: Vec<Link>,
    pub(crate) facts: Vec<FactRef>,
    /// The doc's full text.
    pub(crate) text: String,
    /// 0-based line index where content starts (just after an `@doc` block).
    pub(crate) content_start: usize,
    /// 1-based line of an `@doc` block's opening line, when the file has one.
    pub(crate) doc_block: Option<usize>,
}

impl Doc {
    /// Whether the doc's metadata declares `kind = "adr"`.
    pub(crate) fn is_adr(&self) -> bool {
        self.meta_str("kind") == Some("adr")
    }

    /// A string value from the `@doc` block.
    pub(crate) fn meta_str(&self, key: &str) -> Option<&str> {
        self.meta.as_ref()?.get(key)?.as_str()
    }

    /// Whether a link to `#anchor` resolves in this doc: an explicit anchor or a
    /// heading's slug.
    pub(crate) fn has_anchor(&self, anchor: &str) -> bool {
        self.anchors.iter().any(|(a, _)| a == anchor) || self.slugs.iter().any(|s| s == anchor)
    }

    /// The text of the section `anchor`, without its heading.
    #[cfg(test)]
    pub(crate) fn section_text(&self, anchor: &str) -> Option<String> {
        let s = self.sections.iter().find(|s| s.anchor == anchor)?;
        let lines: Vec<&str> = self.text.lines().collect();
        let (start, end) = (s.body.0.min(lines.len()), s.body.1.min(lines.len()));
        Some(lines[start..end].join("\n"))
    }
}

/// The anchor GitHub gives a heading: lower case, punctuation dropped, spaces as hyphens.
/// `seen` holds the slugs already used in the doc; a repeat gets `-1`, `-2` and so on.
fn slug(heading: &str, seen: &mut Vec<String>) -> String {
    let base: String = heading
        .trim()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c.to_lowercase().next().unwrap_or(c)),
            _ => None,
        })
        .collect();
    let mut out = base.clone();
    let mut n = 0;
    while seen.contains(&out) {
        n += 1;
        out = format!("{base}-{n}");
    }
    seen.push(out.clone());
    out
}

/// Parses `text` (the contents of `path`). Problems found while parsing go to `diags`.
pub(crate) fn parse(path: &str, text: &str, diags: &mut Vec<Diag>) -> Doc {
    let mut d = Doc {
        path: path.to_owned(),
        meta: None,
        anchors: Vec::new(),
        slugs: Vec::new(),
        sections: Vec::new(),
        rules: Vec::new(),
        links: Vec::new(),
        facts: Vec::new(),
        text: text.to_owned(),
        content_start: 0,
        doc_block: None,
    };
    let mut err = |line: usize, msg: String| {
        diags.push(Diag {
            path: path.to_owned(),
            line,
            msg,
            warning: false,
        });
    };

    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;

    if text.starts_with("<!-- @doc") {
        d.doc_block = Some(1);
        match read_block(&lines, 0) {
            Some((body, end)) => {
                d.meta = parse_toml(&body, 1, &mut err);
                i = end + 1;
                d.content_start = i;
            }
            None => err(1, "unterminated `<!-- @doc` block (missing `-->`)".into()),
        }
    }

    let mut fence: Option<&str> = None;
    while i < lines.len() {
        let line = lines[i];
        let n = i + 1;
        let trimmed = line.trim_start();
        if let Some(f) = fence {
            if trimmed.starts_with(f) {
                fence = None;
            }
            i += 1;
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(&trimmed[..3]);
            i += 1;
            continue;
        }
        if let Some(anchor) = anchor_of(line) {
            d.anchors.push((anchor.to_owned(), n));
        }
        if line.starts_with("<!-- @section") {
            err(
                n,
                "`@section` blocks are retired: run `cargo xtask docs strip`".into(),
            );
        }
        let hashes = line.bytes().take_while(|&b| b == b'#').count();
        let heading = (1..=6)
            .contains(&hashes)
            .then(|| line[hashes..].strip_prefix(' '))
            .flatten();
        let own_slug = heading.map(|h| slug(h, &mut d.slugs));
        if let Some(title) = line.strip_prefix("## ") {
            if title.trim() == "Revision history" {
                err(
                    n,
                    "revision history tables are not allowed; history comes from git (R-DOC-005)"
                        .into(),
                );
            }
            let anchor = i
                .checked_sub(1)
                .and_then(|p| anchor_of(lines[p]))
                .map(str::to_owned)
                .or(own_slug)
                .unwrap_or_default();
            d.sections.push(Section {
                anchor,
                line: n,
                body: (i + 1, lines.len()),
            });
        } else if let Some(rest) = line.strip_prefix("### R-") {
            let id = format!("R-{}", rest.split(':').next().unwrap_or_default().trim());
            if i.checked_sub(1).and_then(|p| anchor_of(lines[p])) != Some(id.as_str()) {
                err(
                    n,
                    format!("rule `{id}` must be preceded by `<a id=\"{id}\"></a>`"),
                );
            }
            let mut meta = None;
            if lines
                .get(i + 1)
                .is_some_and(|l| l.starts_with("<!-- @rule"))
            {
                match read_block(&lines, i + 1) {
                    Some((body, end)) => {
                        meta = parse_toml(&body, n + 1, &mut err);
                        i = end;
                    }
                    None => err(n + 1, "unterminated `<!-- @rule` block".into()),
                }
            } else {
                err(
                    n,
                    format!("rule `{id}` must be followed by a `<!-- @rule` block"),
                );
            }
            d.rules.push(Rule { id, line: n, meta });
        }
        i += 1;
    }
    if fence.is_some() {
        err(lines.len(), "unterminated code fence".into());
    }

    // Each body ends where the next section begins: at its anchor line when it has one.
    for k in 1..d.sections.len() {
        let heading = d.sections[k].line - 1;
        let start = match heading.checked_sub(1) {
            Some(p) if anchor_of(lines[p]).is_some() => p,
            _ => heading,
        };
        let prev = &mut d.sections[k - 1];
        prev.body.1 = start.max(prev.body.0);
    }

    scan_inline(text, &mut d);
    d
}

/// The id of an `<a id="…"></a>` line, if `line` is one.
fn anchor_of(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix("<a id=\"")?
        .strip_suffix("\"></a>")
}

/// Reads a metadata block starting at `start` (the `<!-- @kind` line). Returns the TOML body
/// and the index of the closing `-->` line.
fn read_block(lines: &[&str], start: usize) -> Option<(String, usize)> {
    let mut body = String::new();
    for (k, l) in lines.iter().enumerate().skip(start + 1) {
        if l.trim() == "-->" {
            return Some((body, k));
        }
        body.push_str(l);
        body.push('\n');
    }
    None
}

fn parse_toml(body: &str, line: usize, err: &mut impl FnMut(usize, String)) -> Option<toml::Table> {
    match body.parse::<toml::Table>() {
        Ok(t) => Some(t),
        Err(e) => {
            err(line, format!("metadata is not valid TOML: {}", e.message()));
            None
        }
    }
}

/// Collects links and fact markers, skipping code.
fn scan_inline(text: &str, d: &mut Doc) {
    let line_of = |off: usize| text[..off].bytes().filter(|&b| b == b'\n').count() + 1;
    for (ev, range) in Parser::new(text).into_offset_iter() {
        match ev {
            Event::Start(Tag::Link { dest_url, .. }) => {
                d.links.push(Link {
                    dest: dest_url.to_string(),
                    line: line_of(range.start),
                });
            }
            Event::InlineHtml(html) | Event::Html(html) => {
                if let Some(id) = html
                    .trim()
                    .strip_prefix("<!--fact:")
                    .and_then(|s| s.strip_suffix("-->"))
                {
                    let line_start = text[..range.start].rfind('\n').map_or(0, |p| p + 1);
                    d.facts.push(FactRef {
                        id: id.to_owned(),
                        before: text[line_start..range.start].to_owned(),
                        line: line_of(range.start),
                    });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> (Doc, Vec<Diag>) {
        let mut diags = Vec::new();
        let d = parse("t.md", text, &mut diags);
        (d, diags)
    }

    #[test]
    fn parses_sections_rules_links_and_facts() {
        let text = "# T\n\n<a id=\"s\"></a>\n## Sec\n\nSee [x](other.md#y) and `[no](code.md)`.\n\n## Plain One\ntext\n\n<a id=\"R-X-001\"></a>\n### R-X-001: Thing\n<!-- @rule\nstatus = \"active\"\n-->\nbuild 22000<!--fact:min-windows-build-->\n";
        let (d, diags) = p(text);
        assert!(diags.is_empty(), "{diags:?}");
        assert!(d.meta.is_none());
        assert_eq!(d.sections.len(), 2);
        assert_eq!(d.sections[0].anchor, "s");
        assert_eq!(d.sections[1].anchor, "plain-one");
        assert_eq!(
            d.section_text("s").unwrap().trim(),
            "See [x](other.md#y) and `[no](code.md)`."
        );
        assert_eq!(d.rules[0].id, "R-X-001");
        assert!(d.rules[0].meta.as_ref().unwrap().contains_key("status"));
        assert_eq!(d.links.len(), 1, "a link inside code must be ignored");
        assert_eq!(d.links[0].dest, "other.md#y");
        assert_eq!(d.facts[0].id, "min-windows-build");
        assert!(d.facts[0].before.ends_with("22000"));
    }

    #[test]
    fn a_decision_record_keeps_its_doc_block() {
        let (d, diags) = p("<!-- @doc\nid = \"ADR-0001\"\nkind = \"adr\"\n-->\n\n# T\n");
        assert!(diags.is_empty(), "{diags:?}");
        assert!(d.is_adr());
        assert_eq!(d.content_start, 4);
        assert_eq!(d.doc_block, Some(1));
    }

    #[test]
    fn anchors_resolve_by_id_and_by_heading_slug() {
        let (d, _) =
            p("# Top `code` & more\n\n<a id=\"x\"></a>\n## What's new?\n\n### Same\n\n### Same\n");
        for a in ["x", "top-code--more", "whats-new", "same", "same-1"] {
            assert!(d.has_anchor(a), "{a}: {:?}", d.slugs);
        }
        assert!(!d.has_anchor("same-2"));
    }

    #[test]
    fn a_section_block_is_refused() {
        let (_, diags) = p("## Sec\n<!-- @section\ncovers = []\n-->\n");
        assert!(diags.iter().any(|d| d.msg.contains("retired")));
    }

    #[test]
    fn a_rule_needs_its_anchor_and_block() {
        let (_, diags) = p("### R-X-001: Thing\ntext\n");
        assert!(diags.iter().any(|d| d.msg.contains("must be preceded")));
        assert!(diags.iter().any(|d| d.msg.contains("`<!-- @rule` block")));
    }

    #[test]
    fn headings_inside_fences_are_ignored() {
        let (d, diags) = p("```markdown\n## Not a section\n```\n");
        assert!(diags.is_empty(), "{diags:?}");
        assert!(d.sections.is_empty());
    }

    #[test]
    fn revision_history_is_rejected() {
        let (_, diags) = p("## Revision history\n");
        assert!(diags.iter().any(|d| d.msg.contains("R-DOC-005")));
    }

    #[test]
    fn bad_toml_is_reported() {
        let (_, diags) = p("<!-- @doc\nid = \n-->\n");
        assert!(diags.iter().any(|d| d.msg.contains("not valid TOML")));
    }
}
