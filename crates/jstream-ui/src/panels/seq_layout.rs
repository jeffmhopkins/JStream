//! The Sequence panel's sizes and folds: the grips that drag the lane names' column wider
//! and every lane's row taller, kept with the dock ([`SequenceSizes`]), and which of a
//! sequence's lane groups are folded, kept in the browser ([`SeqFolds`]).
//!
//! Docs: docs/UI-FEATURES.md#automation

use crate::dock::SequenceSizes;
use crate::workspace::DockState;
use jstream_control::protocol::TimelineId;
use leptos::prelude::*;
use std::collections::BTreeSet;

/// The panel's sizes: the dock's, so they last and are shared, or the defaults where
/// there is no dock (a test).
#[derive(Clone, Copy)]
pub struct Sizes {
    dock: Option<DockState>,
    local: RwSignal<SequenceSizes>,
}

impl Sizes {
    /// The sizes as the dock keeps them.
    pub fn new() -> Sizes {
        Sizes {
            dock: use_context::<DockState>(),
            local: RwSignal::new(SequenceSizes::default()),
        }
    }

    /// The sizes now, tracked.
    pub fn get(self) -> SequenceSizes {
        match self.dock {
            Some(d) => d.0.with(|d| d.sequence),
            None => self.local.get(),
        }
    }

    /// The sizes now, untracked.
    fn get_untracked(self) -> SequenceSizes {
        match self.dock {
            Some(d) => d.0.with_untracked(|d| d.sequence),
            None => self.local.get_untracked(),
        }
    }

    /// Changes the sizes.
    fn update(self, f: impl FnOnce(&mut SequenceSizes)) {
        match self.dock {
            Some(d) => d.0.update(|d| f(&mut d.sequence)),
            None => self.local.update(f),
        }
    }
}

impl Default for Sizes {
    fn default() -> Self {
        Sizes::new()
    }
}

/// Which way a grip drags.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GripOf {
    /// The names' column's right edge: drags it wider or narrower.
    Names,
    /// A lane's foot: drags every lane's row taller or lower.
    Rows,
}

impl GripOf {
    fn read(self, s: &SequenceSizes) -> f64 {
        match self {
            GripOf::Names => s.names,
            GripOf::Rows => s.rows,
        }
    }

    fn write(self, s: &mut SequenceSizes, from: f64, by: f64) {
        match self {
            GripOf::Names => s.names = SequenceSizes::names_dragged(from, by),
            GripOf::Rows => s.rows = SequenceSizes::rows_dragged(from, by),
        }
    }

    fn reset(self, s: &mut SequenceSizes) {
        let d = SequenceSizes::default();
        match self {
            GripOf::Names => s.names = d.names,
            GripOf::Rows => s.rows = d.rows,
        }
    }

    fn limits(self) -> (f64, f64) {
        match self {
            GripOf::Names => SequenceSizes::NAMES,
            GripOf::Rows => SequenceSizes::ROWS,
        }
    }
}

/// A grip that resizes the names' column or the lanes' rows: a drag (in the page's CSS
/// pixels, as the dock's splitters), the arrow keys in steps of 8 px (Shift for 32), and a
/// double-click or Home back to the default.
#[component]
pub fn Grip(
    /// The sizes it changes.
    sizes: Sizes,
    /// Which one it drags.
    of: GripOf,
) -> impl IntoView {
    let start = StoredValue::new(None::<(f64, f64)>);
    let node = NodeRef::<leptos::html::Div>::new();
    let (class, label, orientation) = match of {
        GripOf::Names => (
            "seq-grip seq-names-grip",
            "Resize the lane names",
            "vertical",
        ),
        GripOf::Rows => (
            "seq-grip seq-rows-grip",
            "Resize the lanes' rows",
            "horizontal",
        ),
    };
    let along = move |e: &leptos::ev::PointerEvent| {
        let (x, y) = crate::ui_scale::pointer(e);
        if of == GripOf::Names { x } else { y }
    };
    let down = move |e: leptos::ev::PointerEvent| {
        if e.button() != 0 {
            return;
        }
        e.prevent_default();
        e.stop_propagation();
        if let Some(el) = node.get_untracked() {
            let _captured = el.set_pointer_capture(e.pointer_id());
        }
        start.set_value(Some((along(&e), of.read(&sizes.get_untracked()))));
    };
    let moving = move |e: leptos::ev::PointerEvent| {
        let Some((at, from)) = start.get_value() else {
            return;
        };
        if e.buttons() == 0 {
            start.set_value(None);
            return;
        }
        let by = along(&e) - at;
        sizes.update(|s| of.write(s, from, by));
    };
    let end = move |_| start.set_value(None);
    let keys = move |e: leptos::ev::KeyboardEvent| {
        let step = if e.shift_key() { 32.0 } else { 8.0 };
        let by = match (of, e.key().as_str()) {
            (GripOf::Names, "ArrowRight") | (GripOf::Rows, "ArrowDown") => step,
            (GripOf::Names, "ArrowLeft") | (GripOf::Rows, "ArrowUp") => -step,
            (_, "Home") => {
                e.prevent_default();
                sizes.update(|s| of.reset(s));
                return;
            }
            _ => return,
        };
        e.prevent_default();
        let from = of.read(&sizes.get_untracked());
        sizes.update(|s| of.write(s, from, by));
    };
    let (min, max) = of.limits();
    view! {
        <div
            class=class
            node_ref=node
            role="separator"
            tabindex="0"
            aria-label=label
            aria-orientation=orientation
            aria-valuemin=min
            aria-valuemax=max
            aria-valuenow=move || of.read(&sizes.get()).round()
            title="Drag to resize · double-click for the default size"
            on:pointerdown=down
            on:pointermove=moving
            on:pointerup=end
            on:pointercancel=end
            on:lostpointercapture=end
            on:dblclick=move |e| {
                e.stop_propagation();
                sizes.update(|s| of.reset(s));
            }
            on:keydown=keys
        ></div>
    }
}

/// The browser storage key of the folded lane groups.
const FOLDS_KEY: &str = "jstream.sequence.folds";

/// Which lane groups are folded, each as its sequence's ID and the group's path
/// (`channel_path::LaneRow::Group`'s key), kept in the browser's storage as the
/// Inspector's folds are, so they last across reloads; with storage off they last as
/// long as the page.
#[derive(Clone, Copy)]
pub struct SeqFolds(RwSignal<BTreeSet<String>>);

impl SeqFolds {
    /// The folds the browser kept, or none.
    pub fn restore() -> SeqFolds {
        let kept = window()
            .local_storage()
            .ok()
            .flatten()
            .and_then(|storage| storage.get_item(FOLDS_KEY).ok().flatten())
            .map(|text| parse(&text))
            .unwrap_or_default();
        SeqFolds(RwSignal::new(kept))
    }

    /// Whether group `key` of sequence `timeline` is folded, tracked.
    pub fn folded(self, timeline: &TimelineId, key: &str) -> bool {
        let entry = entry(timeline, key);
        self.0.with(|f| f.contains(&entry))
    }

    /// Folds group `key` of sequence `timeline`, or unfolds it.
    pub fn toggle(self, timeline: &TimelineId, key: &str) {
        let entry = entry(timeline, key);
        self.0.update(|f| {
            if !f.remove(&entry) {
                f.insert(entry);
            }
        });
        if let Ok(Some(storage)) = window().local_storage() {
            let _ = storage.set_item(FOLDS_KEY, &self.0.with_untracked(stored));
        }
    }
}

/// One fold as kept: the sequence's ID and the group's key, on two lines.
pub fn entry(timeline: &TimelineId, key: &str) -> String {
    format!("{timeline}\n{key}")
}

/// The folds as stored: a JSON list.
pub fn stored(folds: &BTreeSet<String>) -> String {
    serde_json::to_string(folds).unwrap_or_default()
}

/// Stored folds read back; anything else reads as none.
pub fn parse(text: &str) -> BTreeSet<String> {
    serde_json::from_str(text).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_round_trip_and_bad_ones_read_as_none() {
        let mut folds = BTreeSet::new();
        folds.insert(entry(&TimelineId::new("intro"), "Ship.Cabin"));
        assert_eq!(parse(&stored(&folds)), folds);
        assert!(parse("{not a list").is_empty());
    }
}
