//! The workspace's crates, as the docs checks need them.

use std::collections::BTreeSet;

use super::parse::Doc;

/// Every crate in the repository: `(directory, root file)`, from tracked `Cargo.toml`s
/// below the workspace root.
pub(crate) fn crates(paths: &[String]) -> Vec<(&str, &str)> {
    let tracked: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    paths
        .iter()
        .filter_map(|p| p.strip_suffix("/Cargo.toml"))
        .filter_map(|dir| {
            ["lib.rs", "main.rs"].iter().find_map(|f| {
                let root = format!("{dir}/src/{f}");
                tracked.get(root.as_str()).map(|r| (dir, *r))
            })
        })
        .collect()
}

/// The crate that owns `file`: the deepest crate directory containing it, so files of a
/// nested crate don't count toward the outer one.
pub(crate) fn owner<'c>(file: &str, dirs: &[&'c str]) -> Option<&'c str> {
    dirs.iter()
        .copied()
        .filter(|d| file.starts_with(&format!("{d}/")))
        .max_by_key(|d| d.len())
}

/// Crate directories known to the repository, as `crates/<name>` or `apps/<name>`: every
/// existing crate directory, plus every `jstream-…` name in the crate map of
/// `docs/ARCHITECTURE.md` (planned crates). Names on the crate map's `apps/*` row are
/// apps; all others are under `crates/`. Used to flag likely typos in `applies_to` globs,
/// which may otherwise name crates that don't exist yet.
pub(crate) fn known_crates(docs: &[Doc], paths: &[String]) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = crates(paths).iter().map(|(d, _)| (*d).to_owned()).collect();
    if let Some(doc) = docs.iter().find(|d| d.path == "docs/ARCHITECTURE.md")
        && let Some(body) = doc.section_text("crate-map")
    {
        for line in body.lines() {
            let dir = if line.contains("`apps/*`") {
                "apps"
            } else {
                "crates"
            };
            for tok in line.split('`').skip(1).step_by(2) {
                if tok.starts_with("jstream-")
                    && tok
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                {
                    names.insert(format!("{dir}/{tok}"));
                }
            }
        }
    }
    names
}

/// The literal crate directory a glob targets (`crates/<name>` or `apps/<name>`), if the
/// name has no glob syntax.
pub(crate) fn glob_crate(glob: &str) -> Option<&str> {
    let prefix = ["crates/", "apps/"]
        .into_iter()
        .find(|p| glob.starts_with(p))?;
    let name = glob[prefix.len()..].split('/').next()?;
    (!name.is_empty() && !name.contains(['*', '?', '[', '{']))
        .then(|| &glob[..prefix.len() + name.len()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crates_are_found_and_the_deepest_owns_a_file() {
        let paths: Vec<String> = [
            "crates/a/Cargo.toml",
            "crates/a/src/lib.rs",
            "crates/a/fuzz/Cargo.toml",
            "crates/a/fuzz/src/main.rs",
            "crates/b/Cargo.toml",
        ]
        .map(str::to_owned)
        .to_vec();
        let found = crates(&paths);
        assert_eq!(
            found,
            [
                ("crates/a", "crates/a/src/lib.rs"),
                ("crates/a/fuzz", "crates/a/fuzz/src/main.rs")
            ]
        );
        let dirs: Vec<&str> = found.iter().map(|(d, _)| *d).collect();
        assert_eq!(
            owner("crates/a/fuzz/src/x.rs", &dirs),
            Some("crates/a/fuzz")
        );
        assert_eq!(owner("crates/a/src/x.rs", &dirs), Some("crates/a"));
        assert_eq!(owner("docs/x.md", &dirs), None);
    }

    #[test]
    fn a_glob_names_a_crate_only_when_the_name_is_literal() {
        assert_eq!(
            glob_crate("crates/jstream-core/**"),
            Some("crates/jstream-core")
        );
        assert_eq!(glob_crate("apps/jstream-*/**"), None);
        assert_eq!(glob_crate("docs/**"), None);
    }
}
