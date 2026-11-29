//! Showing every driver [`crate::automation`] finds: the Mappings panel's Automation tab
//! (everything in the shown scene and the scenes it nests, or in the whole collection,
//! grouped by scene), and the Inspector's Automation section (what drives the selected
//! item or scene). Each row says what it changes and what drives it, and has Edit,
//! which opens it where it is edited (the Inspector's Motion tab, the scene's
//! properties, the Channels or Sequence panel, the Triggers tab, the source's
//! properties). A motion modifier, a value binding or a channel input also has Bypass
//! and ×, written back through [`crate::mapping_index`].
//!
//! Docs: crates/jstream-ui/README.md#design, docs/UI-FEATURES.md#mappings

use crate::app::SessionContext;
use crate::automation::{self, Driver, Origin};
use crate::dock::PanelId;
use crate::icons::Icon;
use crate::mapping_index;
use crate::store::{Collection, Studio};
use crate::workspace::DockState;
use jstream_control::protocol::{ItemId, SceneId};
use leptos::prelude::*;

/// A request from a row's Edit for the Mappings panel's Triggers tab, which the panel
/// provides to what it holds.
#[derive(Clone, Copy)]
pub struct ShowTriggers(pub Callback<()>);

/// A request for the Inspector's Motion tab: each new number asks for it once.
#[derive(Clone, Copy)]
pub struct ShowMotion(pub RwSignal<u64>);

impl ShowMotion {
    /// The request no one has made yet.
    pub fn new() -> ShowMotion {
        ShowMotion(RwSignal::new(0))
    }
}

impl Default for ShowMotion {
    fn default() -> Self {
        Self::new()
    }
}

/// Opens `origin` where it is edited.
pub fn open(studio: Studio, origin: &Origin) {
    let dock = use_context::<DockState>();
    let show = |panel: PanelId| {
        if let Some(dock) = dock {
            dock.0.update(|d| d.show(panel));
        }
    };
    let scene_dialog = use_context::<crate::panels::scene_properties::SceneDialog>();
    match origin {
        Origin::ItemMotion {
            scene_id, item_id, ..
        } => {
            studio.select_scene(scene_id.clone());
            studio.select_item(Some(item_id.clone()));
            if let Some(motion) = use_context::<ShowMotion>() {
                motion.0.update(|n| *n += 1);
            }
            show(PanelId::Inspector);
        }
        Origin::CameraMotion { scene_id, .. }
        | Origin::CameraFollow { scene_id, .. }
        | Origin::PtzShots { scene_id } => {
            if let Some(dialog) = scene_dialog {
                dialog.open(scene_id.clone());
            }
        }
        Origin::Binding { .. } => show(PanelId::Mappings),
        Origin::ChannelInput { channel_id, .. } => {
            crate::panels::channels::open_channel(studio, channel_id.clone());
        }
        Origin::Trigger(_) => match use_context::<ShowTriggers>() {
            Some(triggers) => triggers.0.run(()),
            None => show(PanelId::Mappings),
        },
        Origin::Sequence {
            scene_id,
            timeline_id,
        } => {
            studio.select_scene(scene_id.clone());
            crate::panels::sequence::open_sequence(studio, timeline_id.clone());
        }
        Origin::PageApi { source_id } => {
            if let Some(dialog) =
                use_context::<crate::panels::source_properties::PropertiesDialog>()
            {
                dialog.open(source_id.clone());
            }
        }
    }
}

/// One driver's row: its tag, what it changes, what drives it, then On, Edit and Remove.
#[component]
fn DriverRow(driver: Driver) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let holder = driver.origin.holder();
    let origin = StoredValue::new(driver.origin.clone());
    let apply = move |edit: Option<jstream_control::protocol::Edit>| {
        if let (Some(edit), Some(s)) = (edit, session.get()) {
            studio.apply(&s, vec![edit]);
        }
    };
    let bypass = holder.clone().zip(driver.enabled).map(|(holder, on)| {
        let holder = StoredValue::new(holder);
        let label = format!("Bypass {}", driver.what);
        view! {
            <button type="button" class="mp-bypass" aria-pressed=(!on).to_string() aria-label=label
                title="Bypass: keep it but stop it applying"
                on:click=move |_| apply(studio.collection.with_untracked(|c| {
                    c.as_ref().and_then(|c| mapping_index::set_enabled(c, &holder.get_value(), !on))
                }))>
                "Bypass"
            </button>
        }
    });
    let remove = holder.map(|holder| {
        let holder = StoredValue::new(holder);
        let label = format!("Remove {}", driver.line());
        view! {
            <button type="button" class="chan-x" aria-label=label title="Remove"
                on:click=move |_| apply(studio.collection.with_untracked(|c| {
                    c.as_ref().and_then(|c| mapping_index::remove(c, &holder.get_value()))
                }))>
                "×"
            </button>
        }
    });
    let tag = driver.origin.tag();
    view! {
        <li class="auto-row" class:off=driver.enabled == Some(false) data-tag=tag.to_lowercase()>
            <span class="auto-tag">{tag}</span>
            <span class="auto-what" title=driver.what.clone()>{driver.what.clone()}</span>
            <span class="auto-by" title=driver.by.clone()>{driver.by.clone()}</span>
            <span class="auto-buttons">
                {bypass}
                <button type="button" class="auto-edit" on:click=move |_| open(studio, &origin.get_value())>"Edit"</button>
                {remove}
            </span>
        </li>
    }
}

/// A list of driver rows.
fn rows_view(rows: Vec<Driver>) -> impl IntoView {
    view! {
        <ul class="auto-list">
            {rows.into_iter().map(|driver| view! { <DriverRow driver=driver /> }).collect_view()}
        </ul>
    }
}

/// The Inspector's Automation section: what drives the selected item (`item`), or the
/// selected scene and the scenes it nests. Shown only while something does.
#[component]
pub fn DrivenBy(
    /// The selected scene, or the scene of the selected item.
    scene: SceneId,
    /// The selected item, if one is.
    #[prop(optional)]
    item: Option<ItemId>,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let scene = StoredValue::new(scene);
    let item = StoredValue::new(item);
    let rows = Memo::new(move |_| {
        studio.collection.with(|c| {
            c.as_ref().map_or_else(Vec::new, |c| {
                let scene = scene.get_value();
                match item.get_value() {
                    Some(item) => automation::of_item(c, &scene, &item),
                    None => automation::in_scene(c, &scene),
                }
            })
        })
    });
    let hint = Signal::derive(move || rows.with(|r| format!("{} driving it", r.len())));
    move || {
        let list = rows.get();
        (!list.is_empty()).then(|| {
            view! {
                <div class="auto-section">
                    <super::inspector::Fold title="Automation" open=true hint=hint>
                        <p class="hint">"What changes this while JStream runs, with nobody at the app."</p>
                        {rows_view(list)}
                    </super::inspector::Fold>
                </div>
            }
        })
    }
}

/// The scene groups of the Automation tab: each scene's rows (`scene` and the scenes it
/// nests, or every scene), then the rows that reach no scene.
pub fn grouped(
    collection: &Collection,
    scene: Option<&SceneId>,
    text: &str,
) -> Vec<(Option<SceneId>, Vec<Driver>)> {
    let text = text.trim().to_lowercase();
    let all: Vec<Driver> = automation::drivers(collection)
        .into_iter()
        .filter(|d| {
            text.is_empty()
                || d.what.to_lowercase().contains(&text)
                || d.by.to_lowercase().contains(&text)
                || d.origin.tag().to_lowercase().contains(&text)
        })
        .collect();
    let shown = scene.map(|s| automation::shown_scenes(collection, s));
    let mut out: Vec<(Option<SceneId>, Vec<Driver>)> = Vec::new();
    for s in &collection.scenes {
        if shown
            .as_ref()
            .is_some_and(|shown| !shown.contains(&s.scene_id))
        {
            continue;
        }
        // Each row under the first scene it reaches, so a source in two scenes is
        // listed once.
        let rows: Vec<Driver> = all
            .iter()
            .filter(|d| d.scenes.first() == Some(&s.scene_id))
            .cloned()
            .collect();
        if !rows.is_empty() {
            out.push((Some(s.scene_id.clone()), rows));
        }
    }
    if let Some(shown) = &shown {
        // A source placed in this scene and another lists under the other first.
        let elsewhere: Vec<Driver> = all
            .iter()
            .filter(|d| {
                d.scenes.first().is_some_and(|f| !shown.contains(f))
                    && d.scenes.iter().any(|s| shown.contains(s))
            })
            .cloned()
            .collect();
        if let Some((_, first)) = out.first_mut() {
            first.extend(elsewhere);
        } else if !elsewhere.is_empty() {
            out.push((scene.cloned(), elsewhere));
        }
    }
    let rest: Vec<Driver> = all.into_iter().filter(|d| d.scenes.is_empty()).collect();
    if !rest.is_empty() {
        out.push((None, rest));
    }
    out
}

/// The Mappings panel's Automation tab.
#[component]
pub fn AutomationTab() -> impl IntoView {
    let studio = expect_context::<Studio>();
    let text = RwSignal::new(String::new());
    let everything = RwSignal::new(false);
    let body = move || {
        let scene = if everything.get() {
            None
        } else {
            studio.selection.with(|s| s.scene.clone())
        };
        let groups = studio.collection.with(|c| {
            c.as_ref()
                .map(|c| {
                    grouped(c, scene.as_ref(), &text.get())
                        .into_iter()
                        .map(|(s, rows)| {
                            let name = s.as_ref().map_or_else(
                                || "Not in a scene (buses, outputs, PTZ, keys)".to_owned(),
                                |s| c.scene(s).map_or_else(|| s.to_string(), |s| s.name.clone()),
                            );
                            (name, rows)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        });
        if groups.is_empty() {
            return view! {
                <p class="hint chan-help">
                    "Nothing here changes by itself."
                </p>
            }
            .into_any();
        }
        groups
            .into_iter()
            .map(|(name, rows)| {
                view! {
                    <section class="prop-section auto-group">
                        <div class="section-head"><span class="eyebrow">{name}</span></div>
                        {rows_view(rows)}
                    </section>
                }
            })
            .collect_view()
            .into_any()
    };
    view! {
        <div class="mp-tools">
            <div class="tree-search mp-search">
                <Icon name="search" size=13 />
                <input
                    type="search"
                    placeholder="Search what changes or what drives it"
                    aria-label="Search automation"
                    prop:value=move || text.get()
                    on:input=move |e| text.set(event_target_value(&e))
                />
            </div>
            <button type="button" class="mp-toggle" aria-pressed=move || everything.get().to_string()
                title="Every scene, not only the one shown and the scenes it nests"
                on:click=move |_| everything.update(|on| *on = !*on)>
                "Every scene"
            </button>
        </div>
        <p class="hint">"Everything that changes the picture or the sound by itself: every motion modifier, mapping, channel input, key and trigger, sequence, follow camera, PTZ shot and page granted live data."</p>
        <div class="auto-groups">{body}</div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_control::protocol::{
        MappingMode, MotionKind, MotionProperty, ValueBinding, ValueTarget,
    };

    fn collection() -> Collection {
        use crate::automation::tests::{item, modifier, scene};
        let a = scene(
            "a",
            vec![item(
                "i",
                "s",
                vec![modifier(
                    "m",
                    MotionProperty::X,
                    MotionKind::Drift {
                        rate_per_s: jstream_control::protocol::Finite32::ONE,
                        wrap: None,
                    },
                )],
            )],
        );
        Collection {
            scenes: vec![a, scene("b", Vec::new())],
            value_bindings: vec![ValueBinding {
                binding_id: "v".into(),
                input: crate::panels::data_read::mod_reader(1, 0.0, 1.0),
                target: ValueTarget::BusGain {
                    bus_id: "master".into(),
                },
                amount: None,
                mode: MappingMode::Replace,
                enabled: true,
            }],
            ..Collection::default()
        }
    }

    #[test]
    fn the_tab_groups_by_scene_then_lists_what_reaches_none() {
        let c = collection();
        let all = grouped(&c, None, "");
        assert_eq!(all.len(), 2, "{all:#?}");
        assert_eq!(all[0].0, Some("a".into()));
        assert_eq!(all[1].0, None);
        let b = grouped(&c, Some(&"b".into()), "");
        assert_eq!(b.len(), 1, "only the rows that reach no scene: {b:#?}");
        assert!(grouped(&c, None, "drift").iter().all(|(s, _)| s.is_some()));
    }
}
