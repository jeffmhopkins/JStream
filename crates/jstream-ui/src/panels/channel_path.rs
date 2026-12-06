//! Channel names as paths. A channel's name stays free text, but the UI reads
//! it as a path from an object to what it sets, its parts joined by `.`:
//! `Logo.Opacity`, `Ship.Cabin.Light.Intensity`. A `›` joins parts too, as names made
//! before paths read (`Logo › Opacity`).
//!
//! A `.` joins two parts only between two characters that are neither spaces nor dots
//! and not both digits, so `Vol. 2`, `1.5x` and `v1.2` stay one part.
//!
//! The Sequence panel groups its lanes by these paths ([`lane_rows`]): lanes whose
//! names share a first part sit under a header named after it, which folds them away,
//! and each lane shows the rest of its name. Renaming a channel moves its lane to
//! another group, so a group is made by naming, not by a separate list; renaming a
//! group ([`rename_group`]) renames that part of every channel whose lane sits under it.
//! Within a group, lanes keep the timeline's order, which a drag on a lane's grip
//! changes.

use crate::panels::map_target::MapTarget;
use crate::store::Collection;
use jstream_control::protocol::{
    BusId, FilterId, FilterOwner, KindDescriptor, SourceId, ValueTarget,
};
use std::collections::HashMap;

/// What joins a path's parts in a name this UI makes.
pub const JOIN: char = '.';

/// Whether the `.` between `before` and `after` joins two parts.
fn joins(before: Option<char>, after: Option<char>) -> bool {
    let (Some(b), Some(a)) = (before, after) else {
        return false;
    };
    let plain = |c: char| !c.is_whitespace() && c != '.';
    plain(b) && plain(a) && !(b.is_ascii_digit() && a.is_ascii_digit())
}

/// Whether `text` reads as a file or domain name, `intro.mp4`, `example.com`: what
/// follows its last `.` is 2 to 4 lower-case ASCII letters and digits, a letter among
/// them, as an extension or a top-level domain is. Its dots then join no parts.
fn file_like(text: &str) -> bool {
    let text = text.trim();
    let Some((head, tail)) = text.rsplit_once('.') else {
        return false;
    };
    !head.is_empty()
        && (2..=4).contains(&tail.len())
        && tail
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && tail.chars().any(|c| c.is_ascii_lowercase())
}

/// `name`'s parts, trimmed, empty ones left out. A name with no join is one part. A `›`
/// always joins; a `.` joins as `joins` says, except in a stretch between `›`s that
/// reads as a file or domain name (`file_like`).
pub fn parts(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for stretch in name.split('›') {
        if file_like(stretch) {
            out.push(stretch.to_owned());
            continue;
        }
        let chars: Vec<char> = stretch.chars().collect();
        let mut part = String::new();
        for (n, &c) in chars.iter().enumerate() {
            let split = c == '.'
                && joins(
                    n.checked_sub(1).and_then(|p| chars.get(p)).copied(),
                    chars.get(n + 1).copied(),
                );
            if split {
                out.push(std::mem::take(&mut part));
            } else {
                part.push(c);
            }
        }
        out.push(part);
    }
    out.into_iter()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect()
}

/// `parts` as a name, which [`parts`] reads back: joined by `.`, each part's own joining
/// dots made `·`; or, when a part is a file or domain name (`file_like`, `intro.mp4`)
/// or the dotted name would read as one (`Logo.v2`), joined by ` › `, so it still reads
/// back as its parts: `intro.mp4 › Volume`, `Logo › v2`.
pub fn join<S: AsRef<str>>(parts: &[S]) -> String {
    let parts: Vec<&str> = parts
        .iter()
        .map(|p| p.as_ref().trim())
        .filter(|p| !p.is_empty())
        .collect();
    let files = parts.iter().any(|p| file_like(p));
    let shown: Vec<String> = parts
        .iter()
        .map(|p| {
            if file_like(p) {
                return p.replace('›', "·");
            }
            let chars: Vec<char> = p.chars().collect();
            chars
                .iter()
                .enumerate()
                .map(|(n, &c)| {
                    let inner = c == '.'
                        && joins(
                            n.checked_sub(1).and_then(|p| chars.get(p)).copied(),
                            chars.get(n + 1).copied(),
                        );
                    if inner { '·' } else { c }
                })
                .collect::<String>()
                .replace('›', "·")
        })
        .collect();
    // Dots would read back as one part when a part is a file or domain name, or when
    // the whole name reads as one (`Logo.v2`, `Cam.zoom`): ` › ` then.
    let dotted = shown.join(".");
    if files || (shown.len() > 1 && file_like(&dotted)) {
        shown.join(" › ")
    } else {
        dotted
    }
}

/// A name for a new channel that a setting follows: the path from what owns the setting
/// to the setting, `Logo.Opacity`, `Logo.Blur.Radius`, `Music.Volume`, `Logo.Visible`.
/// `setting` is the setting's own name, which names a source's or a filter's setting; a
/// target this can't place is named by `setting` alone.
pub fn setting_path(
    collection: &Collection,
    descriptors: &HashMap<String, KindDescriptor>,
    target: &ValueTarget,
    setting: &str,
) -> String {
    let bus = |bus_id: &BusId| {
        collection
            .buses
            .iter()
            .find(|b| &b.bus_id == bus_id)
            .map_or_else(|| bus_id.to_string(), |b| b.name.clone())
    };
    let owner = |owner: &FilterOwner| match owner {
        FilterOwner::Source { source_id } => collection.source_name(source_id),
        _ => "Master".to_owned(),
    };
    let filter = |owner: &FilterOwner, filter_id: &FilterId| {
        let kind = match owner {
            FilterOwner::Source { source_id } => collection.source(source_id).and_then(|s| {
                s.filters
                    .video
                    .iter()
                    .chain(&s.filters.audio)
                    .find(|f| &f.filter_id == filter_id)
                    .map(|f| f.kind.clone())
            }),
            _ => None,
        };
        kind.map_or_else(
            || filter_id.to_string(),
            |k| {
                descriptors
                    .get(&k)
                    .map_or_else(|| words(&k), |d| d.name.clone())
            },
        )
    };
    let source = |source_id: &SourceId| collection.source_name(source_id);
    let path: Vec<String> = match target {
        ValueTarget::SourceSetting { source_id, .. } => vec![source(source_id), setting.into()],
        ValueTarget::SourceGain { source_id } => vec![source(source_id), "Volume".into()],
        ValueTarget::SourceMute { source_id } => vec![source(source_id), "Mute".into()],
        ValueTarget::FilterSetting {
            owner: o,
            filter_id,
            ..
        } => vec![owner(o), filter(o, filter_id), setting.into()],
        ValueTarget::FilterEnabled {
            owner: o,
            filter_id,
        } => vec![owner(o), filter(o, filter_id), "On".into()],
        ValueTarget::BusGain { bus_id } => vec![bus(bus_id), "Fader".into()],
        ValueTarget::BusMute { bus_id } => vec![bus(bus_id), "Mute".into()],
        ValueTarget::SendGain { source_id, bus_id } => {
            vec![source(source_id), format!("Send to {}", bus(bus_id))]
        }
        ValueTarget::ItemVisible { item_id, .. } => vec![
            collection
                .item(item_id)
                .map_or_else(|| item_id.to_string(), |(_, item)| source(&item.source_id)),
            "Visible".into(),
        ],
        _ => vec![setting.into()],
    };
    let name = join(&path);
    if name.is_empty() {
        "Channel".into()
    } else {
        name
    }
}

/// [`setting_path`] for anything a mapping drives: an item's property is named after
/// the item's source, `Logo.Opacity`.
pub fn map_path(
    collection: &Collection,
    descriptors: &HashMap<String, KindDescriptor>,
    target: &MapTarget,
    setting: &str,
) -> String {
    match target {
        MapTarget::Value(target) => setting_path(collection, descriptors, target, setting),
        MapTarget::Item { item, .. } => {
            let owner = collection
                .item(item)
                .map(|(_, i)| collection.source_name(&i.source_id));
            match owner {
                Some(owner) => join(&[owner.as_str(), setting]),
                None => join(&[setting]),
            }
        }
        // A scene's camera: `Main.Camera.Field of view`.
        MapTarget::Camera { scene, .. } => {
            let name = collection
                .scene(scene)
                .map_or_else(|| scene.to_string(), |s| s.name.clone());
            join(&[name.as_str(), "Camera", setting])
        }
    }
}

/// A kind ID as words: `color_correction` → `Color correction`.
fn words(id: &str) -> String {
    let spaced = id.replace(['_', '-'], " ");
    let mut chars = spaced.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// `name`, or the first of `name 2`, `name 3` and so on that no name in `taken` has.
pub fn free_name(name: &str, taken: &[&str]) -> String {
    let free = |n: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if free(name) {
        return name.to_owned();
    }
    (2..)
        .map(|n| format!("{name} {n}"))
        .find(|n| free(n))
        .unwrap_or_else(|| name.to_owned())
}

/// One row of the Sequence panel's lane list, in the order shown.
#[derive(Clone, Debug, PartialEq)]
pub enum LaneRow {
    /// A group's header.
    Group {
        /// The group's path, its parts joined by `.`: what its fold is remembered by.
        key: String,
        /// What the header says: its own part, or the parts of a group that holds only
        /// one group joined by `.`, `Ship.Cabin`.
        label: String,
        /// How deep it sits: 0 at the top.
        depth: usize,
        /// How many lanes it holds, in all.
        lanes: usize,
        /// The keys of the groups it sits in, outermost first.
        within: Vec<String>,
        /// Its whole path, as parts: those of the groups it sits in, then its own.
        path: Vec<String>,
        /// How many of the path's last parts are its own, the ones its label shows.
        own: usize,
    },
    /// A lane.
    Lane {
        /// Its index in the timeline's lanes.
        index: usize,
        /// The parts its group's header already shows left out, but the last, joined:
        /// shown faint before [`LaneRow::Lane::leaf`] (`Cabin.Light.`), and the first
        /// to be cut when the column is narrow.
        lead: String,
        /// Its name's last part.
        leaf: String,
        /// How deep it sits: 0 at the top.
        depth: usize,
        /// The keys of the groups it sits in, outermost first.
        within: Vec<String>,
    },
}

impl LaneRow {
    /// The keys of the groups this row sits in.
    pub fn within(&self) -> &[String] {
        match self {
            LaneRow::Group { within, .. } | LaneRow::Lane { within, .. } => within,
        }
    }
}

/// A node of the tree of paths: its lanes and child nodes, in the order they first
/// appear.
#[derive(Default)]
struct Node {
    part: String,
    items: Vec<Item>,
}

enum Item {
    Lane(usize, Vec<String>),
    Node(Node),
}

impl Node {
    fn lanes(&self) -> usize {
        self.items
            .iter()
            .map(|i| match i {
                Item::Lane(..) => 1,
                Item::Node(n) => n.lanes(),
            })
            .sum()
    }

    /// Adds lane `index` with the `rest` of its path below this node.
    fn add(&mut self, index: usize, rest: &[String]) {
        if rest.len() <= 1 {
            self.items.push(Item::Lane(index, rest.to_vec()));
            return;
        }
        let found = self.items.iter_mut().find_map(|i| match i {
            Item::Node(n) if n.part == rest[0] => Some(n),
            _ => None,
        });
        match found {
            Some(n) => n.add(index, &rest[1..]),
            None => {
                let mut n = Node {
                    part: rest[0].clone(),
                    items: Vec::new(),
                };
                n.add(index, &rest[1..]);
                self.items.push(Item::Node(n));
            }
        }
    }

    /// Every lane below this node with its path below it.
    fn flatten(&self, above: &[String], out: &mut Vec<(usize, Vec<String>)>) {
        let mut here = above.to_vec();
        here.push(self.part.clone());
        for item in &self.items {
            match item {
                Item::Lane(index, rest) => {
                    let mut path = here.clone();
                    path.extend(rest.iter().cloned());
                    out.push((*index, path));
                }
                Item::Node(n) => n.flatten(&here, out),
            }
        }
    }
}

/// The rows of the lane list for lanes named `names` (each lane's index and its
/// channel's name), groups first where their first lane was. A group forms where two
/// or more lanes share a part of their paths; a lane alone under a part shows its whole
/// rest. A group holding only one group and no lane of its own merges with it into one
/// header, `Ship.Cabin`.
pub fn lane_rows(names: &[(usize, String)]) -> Vec<LaneRow> {
    let mut root = Node::default();
    for (index, name) in names {
        let mut path = parts(name);
        if path.is_empty() {
            path.push(name.clone());
        }
        root.add(*index, &path);
    }
    let mut rows = Vec::new();
    emit(&root.items, 0, &[], &[], &mut rows);
    rows
}

/// The names lanes get when the group at `path`, whose last `own` parts are its own,
/// is renamed `to`: for each of `names` (a channel's ID and name) whose path runs
/// through the group, its ID and its name with the group's own parts made `to`'s.
/// Nothing, when `to` has no parts or changes nothing.
pub fn rename_group(
    names: &[(String, String)],
    path: &[String],
    own: usize,
    to: &str,
) -> Vec<(String, String)> {
    let to = parts(to);
    let own = own.min(path.len());
    let above = &path[..path.len() - own];
    if to.is_empty() || to[..] == path[path.len() - own..] {
        return Vec::new();
    }
    names
        .iter()
        .filter_map(|(id, name)| {
            let mut p = parts(name);
            if p.len() <= path.len() || p[..path.len()] != path[..] {
                return None;
            }
            let rest = p.split_off(path.len());
            let renamed: Vec<&String> = above.iter().chain(&to).chain(&rest).collect();
            Some((id.clone(), join(&renamed)))
        })
        .collect()
}

/// The rows for `items`, `depth` deep, inside the groups `within`, whose parts are
/// `above`.
fn emit(
    items: &[Item],
    depth: usize,
    within: &[String],
    above: &[String],
    rows: &mut Vec<LaneRow>,
) {
    let key = |label: &str| {
        within
            .last()
            .map_or_else(|| label.to_owned(), |k| format!("{k}.{label}"))
    };
    for item in items {
        match item {
            Item::Lane(index, rest) => rows.push(lane(*index, rest, depth, within)),
            Item::Node(node) if node.lanes() == 1 => {
                let mut flat = Vec::new();
                node.flatten(&[], &mut flat);
                for (index, path) in flat {
                    rows.push(lane(index, &path, depth, within));
                }
            }
            Item::Node(node) => {
                // A run of groups that each hold only one group is one header.
                let mut label = vec![node.part.clone()];
                let mut node = node;
                while let [Item::Node(only)] = node.items.as_slice()
                    && only.lanes() > 1
                {
                    label.push(only.part.clone());
                    node = only;
                }
                let own = label.len();
                let path: Vec<String> = above.iter().cloned().chain(label.clone()).collect();
                let label = label.join(".");
                let key = key(&label);
                rows.push(LaneRow::Group {
                    key: key.clone(),
                    label,
                    depth,
                    lanes: node.lanes(),
                    within: within.to_vec(),
                    path: path.clone(),
                    own,
                });
                let mut inside = within.to_vec();
                inside.push(key);
                emit(&node.items, depth + 1, &inside, &path, rows);
            }
        }
    }
}

/// A lane's row: its path's last part as its leaf, the rest as its lead.
fn lane(index: usize, path: &[String], depth: usize, within: &[String]) -> LaneRow {
    let (leaf, lead) = path
        .split_last()
        .map_or((String::new(), String::new()), |(leaf, lead)| {
            let lead = if lead.is_empty() {
                String::new()
            } else {
                format!("{}.", lead.join("."))
            };
            (leaf.clone(), lead)
        });
    LaneRow::Lane {
        index,
        lead,
        leaf,
        depth,
        within: within.to_vec(),
    }
}

/// Whether `row` is hidden by a folded group it sits in.
pub fn hidden(row: &LaneRow, folded: impl Fn(&str) -> bool) -> bool {
    row.within().iter().any(|k| folded(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_reads_as_a_path() {
        assert_eq!(
            parts("Ship.Cabin.Light.Intensity"),
            ["Ship", "Cabin", "Light", "Intensity"]
        );
        assert_eq!(parts("Logo › Blur › Radius"), ["Logo", "Blur", "Radius"]);
        assert_eq!(parts("Key light"), ["Key light"]);
        assert_eq!(parts("Vol. 2"), ["Vol. 2"], "a dot before a space");
        assert_eq!(parts("Speed 1.5x"), ["Speed 1.5x"], "a decimal point");
        assert_eq!(parts("Track.2"), ["Track", "2"]);
        assert_eq!(parts("Wait..."), ["Wait..."]);
        assert_eq!(parts(".Logo..Opacity."), [".Logo..Opacity."]);
        assert_eq!(parts("  "), Vec::<String>::new());
        // A file or a domain stays whole, alone or as a part.
        assert_eq!(parts("intro.mp4"), ["intro.mp4"]);
        assert_eq!(parts("www.example.com"), ["www.example.com"]);
        assert_eq!(parts("Video › intro.mp4"), ["Video", "intro.mp4"]);
        assert_eq!(parts("Logo.Opacity"), ["Logo", "Opacity"]);
        assert_eq!(parts("Logo.X"), ["Logo", "X"], "upper case is no extension");
        assert_eq!(parts("Ship.Engine.Thrust"), ["Ship", "Engine", "Thrust"]);
        // The rule's cost: a short lower-case last part reads as an extension too.
        assert_eq!(parts("Logo.v2"), ["Logo.v2"]);
    }

    #[test]
    fn a_joined_path_reads_back_as_its_parts() {
        let name = join(&["Mr.X", "Vol. 2", "Blur › Radius", " Size "]);
        assert_eq!(name, "Mr·X.Vol. 2.Blur · Radius.Size");
        assert_eq!(parts(&name), ["Mr·X", "Vol. 2", "Blur · Radius", "Size"]);
        let name = join(&["intro.mp4", "Volume"]);
        assert_eq!(name, "intro.mp4 › Volume");
        assert_eq!(parts(&name), ["intro.mp4", "Volume"]);
        // Parts whose dotted join would read as a file name join with `›` instead.
        for path in [["Logo", "v2"], ["Cam", "zoom"], ["clip", "mp4"]] {
            let name = join(&path);
            assert_eq!(name, format!("{} › {}", path[0], path[1]));
            assert_eq!(parts(&name), path, "{name} reads back");
        }
        assert_eq!(join(&["Logo", "Opacity"]), "Logo.Opacity");
    }

    #[test]
    fn a_taken_name_is_numbered() {
        assert_eq!(free_name("Channel", &[]), "Channel");
        assert_eq!(free_name("Channel", &["channel", "Channel 2"]), "Channel 3");
    }

    fn named(names: &[&str]) -> Vec<(usize, String)> {
        names
            .iter()
            .enumerate()
            .map(|(n, s)| (n, (*s).to_owned()))
            .collect()
    }

    fn group(key: &str, label: &str, depth: usize, lanes: usize, within: &[&str]) -> LaneRow {
        LaneRow::Group {
            key: key.into(),
            label: label.into(),
            depth,
            lanes,
            within: within.iter().map(|s| (*s).to_owned()).collect(),
            path: parts(key),
            own: parts(label).len(),
        }
    }

    fn lane(index: usize, lead: &str, leaf: &str, depth: usize, within: &[&str]) -> LaneRow {
        LaneRow::Lane {
            index,
            lead: lead.into(),
            leaf: leaf.into(),
            depth,
            within: within.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn lanes_group_by_their_shared_parts() {
        let rows = lane_rows(&named(&[
            "Ship.Cabin.Light.Intensity",
            "Stage power",
            "Ship.Cabin.Light.Hue",
            "Ship.Engine.Glow",
            "Logo.Opacity",
            "Ship.Cabin.Door",
        ]));
        assert_eq!(
            rows,
            vec![
                group("Ship", "Ship", 0, 4, &[]),
                group("Ship.Cabin", "Cabin", 1, 3, &["Ship"]),
                group("Ship.Cabin.Light", "Light", 2, 2, &["Ship", "Ship.Cabin"]),
                lane(
                    0,
                    "",
                    "Intensity",
                    3,
                    &["Ship", "Ship.Cabin", "Ship.Cabin.Light"]
                ),
                lane(2, "", "Hue", 3, &["Ship", "Ship.Cabin", "Ship.Cabin.Light"]),
                lane(5, "", "Door", 2, &["Ship", "Ship.Cabin"]),
                lane(3, "Engine.", "Glow", 1, &["Ship"]),
                lane(1, "", "Stage power", 0, &[]),
                lane(4, "Logo.", "Opacity", 0, &[]),
            ]
        );
    }

    #[test]
    fn a_group_of_one_group_is_one_header() {
        let rows = lane_rows(&named(&["Ship.Cabin.Light", "Ship.Cabin.Door"]));
        assert_eq!(
            rows,
            vec![
                group("Ship.Cabin", "Ship.Cabin", 0, 2, &[]),
                lane(0, "", "Light", 1, &["Ship.Cabin"]),
                lane(1, "", "Door", 1, &["Ship.Cabin"]),
            ]
        );
    }

    #[test]
    fn a_folded_group_hides_what_it_holds() {
        let rows = lane_rows(&named(&["A.B.x", "A.B.y", "A.z"]));
        let shown: Vec<_> = rows
            .iter()
            .filter(|r| !hidden(r, |k| k == "A.B"))
            .cloned()
            .collect();
        assert_eq!(
            shown,
            vec![
                group("A", "A", 0, 3, &[]),
                group("A.B", "B", 1, 2, &["A"]),
                lane(2, "", "z", 1, &["A"]),
            ]
        );
    }

    #[test]
    fn an_unnamed_lane_keeps_its_name() {
        assert_eq!(lane_rows(&named(&[" "])), vec![lane(0, "", " ", 0, &[])]);
    }

    #[test]
    fn renaming_a_group_renames_its_part_in_every_lane_under_it() {
        let names: Vec<(String, String)> = [
            ("a", "Ship.Cabin.Light.Intensity"),
            ("b", "Ship.Cabin.Fan"),
            ("c", "Ship.Deck.Light"),
            ("d", "Ship"),
        ]
        .iter()
        .map(|(id, n)| ((*id).to_owned(), (*n).to_owned()))
        .collect();
        let path = |p: &[&str]| p.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let out = |v: &[(&str, &str)]| {
            v.iter()
                .map(|(id, n)| ((*id).to_owned(), (*n).to_owned()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rename_group(&names, &path(&["Ship", "Cabin"]), 1, "Cockpit"),
            out(&[
                ("a", "Ship.Cockpit.Light.Intensity"),
                ("b", "Ship.Cockpit.Fan")
            ])
        );
        // A header that merges two parts renames both, and may take more or fewer.
        assert_eq!(
            rename_group(&names, &path(&["Ship", "Cabin"]), 2, "Boat"),
            out(&[("a", "Boat.Light.Intensity"), ("b", "Boat.Fan")])
        );
        // The top group: every lane under it, not the lane named only for it.
        assert_eq!(rename_group(&names, &path(&["Ship"]), 1, "Boat").len(), 3);
        assert!(rename_group(&names, &path(&["Ship"]), 1, " ").is_empty());
        assert!(rename_group(&names, &path(&["Ship"]), 1, "Ship").is_empty());
    }

    #[test]
    fn a_group_knows_its_path_and_its_own_parts() {
        let rows = lane_rows(&named(&[
            "Ship.Cabin.Light",
            "Ship.Cabin.Fan",
            "Ship.Deck.A",
            "Ship.Deck.B",
        ]));
        let LaneRow::Group { path, own, .. } = &rows[0] else {
            panic!("a group first");
        };
        assert_eq!((path.clone(), *own), (vec!["Ship".to_owned()], 1));
        let LaneRow::Group { path, own, key, .. } = &rows[1] else {
            panic!("then its first group");
        };
        assert_eq!(key, "Ship.Cabin");
        assert_eq!(
            (path.clone(), *own),
            (vec!["Ship".to_owned(), "Cabin".to_owned()], 1)
        );
    }
}
