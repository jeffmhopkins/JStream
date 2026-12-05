//! `state.preview`: what a batch would change, field by field, without applying it.

use crate::Graph;
use jstream_protocol::{
    Edit, MAX_PREVIEW_CHANGES, OutputId, ProtocolError, QueryResult, Rev, StateChange,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

impl Graph {
    /// The `state.preview` result for `edits`: applies them to a copy, as
    /// [`apply_with_running`](Self::apply_with_running) would apply them to this graph,
    /// and compares `state.get` before and after. Fails as that batch would, and changes
    /// nothing here.
    pub fn preview(
        &self,
        edits: &[Edit],
        expected_rev: Option<Rev>,
        running: &BTreeSet<OutputId>,
    ) -> Result<QueryResult, ProtocolError> {
        let mut copy = self.clone();
        copy.apply_with_running(edits, expected_rev, running)?;
        let encode = |graph: &Graph| {
            serde_json::to_value(graph.state_get()).map_err(|e| ProtocolError::Internal {
                reason: format!("could not encode the state: {e}"),
            })
        };
        let (mut before, mut after) = (encode(self)?, encode(&copy)?);
        // `rev` always moves by one; the `type` tag never does.
        for value in [&mut before, &mut after] {
            if let Some(object) = value.as_object_mut() {
                object.remove("rev");
                object.remove("type");
            }
        }
        let mut changes = Vec::new();
        diff("", Some(&before), Some(&after), &mut changes);
        let omitted = changes.len().saturating_sub(MAX_PREVIEW_CHANGES);
        changes.truncate(MAX_PREVIEW_CHANGES);
        Ok(QueryResult::StatePreview {
            rev: self.rev(),
            changes,
            omitted: u32::try_from(omitted).unwrap_or(u32::MAX),
        })
    }
}

/// Appends to `out` each place `before` and `after` differ, under `path`. Objects are
/// compared field by field, and lists by element ID where every element has one
/// ([`list_key`]), else by position when the length holds; anything else that differs is
/// one change.
fn diff(path: &str, before: Option<&Value>, after: Option<&Value>, out: &mut Vec<StateChange>) {
    if before == after {
        return;
    }
    match (before, after) {
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            let keys: Vec<&String> = a
                .keys()
                .chain(b.keys().filter(|k| !a.contains_key(*k)))
                .collect();
            for key in keys {
                diff(&join(path, key), a.get(key), b.get(key), out);
            }
        }
        (Some(Value::Array(a)), Some(Value::Array(b))) => {
            if let Some(key) = list_key(field_name(path), a, b) {
                let index = |list: &[Value]| -> BTreeMap<String, usize> {
                    list.iter()
                        .enumerate()
                        .filter_map(|(i, v)| Some((v.get(key)?.as_str()?.to_owned(), i)))
                        .collect()
                };
                let (ia, ib) = (index(a), index(b));
                // In the order of `before`, then what `after` adds, in its order.
                let ids = a
                    .iter()
                    .chain(b.iter())
                    .filter_map(|v| v.get(key)?.as_str())
                    .fold(Vec::<&str>::new(), |mut ids, id| {
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                        ids
                    });
                for id in ids {
                    diff(
                        &format!("{path}[{id}]"),
                        ia.get(id).map(|&i| &a[i]),
                        ib.get(id).map(|&i| &b[i]),
                        out,
                    );
                }
            } else if a.len() == b.len() {
                for (i, (x, y)) in a.iter().zip(b).enumerate() {
                    diff(&format!("{path}[{i}]"), Some(x), Some(y), out);
                }
            } else {
                out.push(change(path, before, after));
            }
        }
        _ => out.push(change(path, before, after)),
    }
}

fn change(path: &str, before: Option<&Value>, after: Option<&Value>) -> StateChange {
    StateChange {
        path: path.to_owned(),
        before: before.cloned(),
        after: after.cloned(),
    }
}

/// The name of the field at the end of `path`, or `""` when it ends in a list element.
fn field_name(path: &str) -> &str {
    if path.ends_with(']') {
        ""
    } else {
        path.rsplit('.').next().unwrap_or(path)
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

/// The field that identifies each element of both lists, named `field` in their parent:
/// the singular of `field` plus `_id` (`scenes` → `scene_id`) when the first element has
/// it, else the first field of the first element whose name ends in `_id`; either only if
/// every element of both is an object with a string there and no two in one list share it.
fn list_key<'a>(field: &str, a: &'a [Value], b: &'a [Value]) -> Option<&'a str> {
    let first: &Map<String, Value> = a.iter().chain(b).next()?.as_object()?;
    let singular = field
        .strip_suffix("ies")
        .map(|stem| format!("{stem}y"))
        .or_else(|| field.strip_suffix('s').map(str::to_owned));
    let named = singular.and_then(|one| first.get_key_value(&format!("{one}_id")));
    let key = match named {
        Some((key, _)) => key,
        None => first.keys().find(|k| k.ends_with("_id"))?,
    };
    let unique = |list: &[Value]| {
        let mut seen = BTreeSet::new();
        list.iter().all(|v| {
            v.get(key)
                .and_then(Value::as_str)
                .is_some_and(|id| seen.insert(id))
        })
    };
    (unique(a) && unique(b)).then_some(key.as_str())
}

#[cfg(test)]
mod tests {
    use super::diff;
    use serde_json::json;

    fn paths(before: serde_json::Value, after: serde_json::Value) -> Vec<String> {
        let mut out = Vec::new();
        diff("", Some(&before), Some(&after), &mut out);
        out.into_iter().map(|c| c.path).collect()
    }

    #[test]
    fn lists_with_ids_are_compared_by_id() {
        let before =
            json!({"scenes": [{"scene_id": "a", "name": "A"}, {"scene_id": "b", "name": "B"}]});
        // `b` renamed and moved first, `a` gone, `c` new.
        let after =
            json!({"scenes": [{"scene_id": "b", "name": "Wide"}, {"scene_id": "c", "name": "C"}]});
        assert_eq!(
            paths(before, after),
            ["scenes[a]", "scenes[b].name", "scenes[c]"]
        );
    }

    /// An element that also names other things by ID is keyed by its own.
    #[test]
    fn a_list_is_keyed_by_its_own_kind_of_id() {
        let before = json!({"items": [
            {"group_id": "g1", "item_id": "a", "x": 0},
            {"group_id": "g2", "item_id": "b", "x": 0},
        ]});
        let after = json!({"items": [
            {"group_id": "g1", "item_id": "a", "x": 0},
            {"group_id": "g2", "item_id": "b", "x": 9},
        ]});
        assert_eq!(paths(before, after), ["items[b].x"]);
        let before = json!({"entries": [{"entry_id": "e", "a_id": "z", "v": 1}]});
        let after = json!({"entries": [{"entry_id": "e", "a_id": "z", "v": 2}]});
        assert_eq!(paths(before, after), ["entries[e].v"]);
    }

    #[test]
    fn lists_without_ids_are_compared_by_position_or_whole() {
        assert_eq!(
            paths(json!({"xs": [1, 2, 3]}), json!({"xs": [1, 5, 3]})),
            ["xs[1]"]
        );
        assert_eq!(
            paths(json!({"xs": [1, 2]}), json!({"xs": [1, 2, 3]})),
            ["xs"]
        );
        // Two elements sharing an ID can't be told apart by it.
        let twice = json!({"xs": [{"x_id": "a", "v": 1}, {"x_id": "a", "v": 2}]});
        let changed = json!({"xs": [{"x_id": "a", "v": 1}, {"x_id": "a", "v": 3}]});
        assert_eq!(paths(twice, changed), ["xs[1].v"]);
    }

    #[test]
    fn fields_added_and_removed_carry_one_side() {
        let mut out = Vec::new();
        diff(
            "",
            Some(&json!({"a": 1, "gone": true})),
            Some(&json!({"a": 1, "new": "x"})),
            &mut out,
        );
        assert_eq!(out.len(), 2);
        assert_eq!(
            (out[0].path.as_str(), out[0].after.is_none()),
            ("gone", true)
        );
        assert_eq!(
            (out[1].path.as_str(), out[1].before.is_none()),
            ("new", true)
        );
    }
}
