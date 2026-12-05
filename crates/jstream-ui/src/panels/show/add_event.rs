//! The Edit view's "Add event at…" editor: a one-off event (a cue that isn't a
//! sequence clip) on a sequence track, built as the Sequence panel's Events lane builds
//! one ([`crate::panels::events`]). It offers that lane's kinds less the two a show
//! does its own way: a scene goes on program from the program track, and a sequence
//! plays from "Add sequence at…" as a clip. An event on an item, a keyframe or a source
//! picks its scene first, since a show has no scene of its own.

use super::{ShowPanel, edits};
use crate::panels::events::{EventKind, action, objects, place};
use crate::store::Studio;
use jstream_control::protocol::{SceneId, TimelineId};
use leptos::prelude::*;
use leptos::wasm_bindgen::JsCast;

/// The kinds of event a show offers, in the editor's order.
pub const KINDS: [EventKind; 8] = [
    EventKind::Show,
    EventKind::Hide,
    EventKind::Toggle,
    EventKind::Keyframe,
    EventKind::ChannelOn,
    EventKind::ChannelOff,
    EventKind::Stop,
    EventKind::Restart,
];

/// Whether an event of `kind` acts on something in one scene, so the editor asks which.
pub fn needs_scene(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Show
            | EventKind::Hide
            | EventKind::Toggle
            | EventKind::Keyframe
            | EventKind::Restart
    )
}

/// Where the editor opens and what it adds to.
#[derive(Clone, Debug, PartialEq)]
pub struct Adding {
    /// When the event fires, in ms of show time.
    pub at_ms: u32,
    /// The sequence track it goes on; `None` for the first (made if there is none).
    pub track: Option<String>,
    /// Where it opens, in the page's CSS pixels.
    pub x: f64,
    /// Where it opens, in CSS pixels from the viewport's top.
    pub y: f64,
}

/// The editor, while `adding` holds where it opened.
#[component]
pub fn AddEvent(
    /// Where the editor opened, while it is open; it clears it when it closes.
    adding: RwSignal<Option<Adding>>,
) -> impl IntoView {
    let panel = expect_context::<ShowPanel>();
    let studio = use_context::<Studio>();
    let show_id = move || panel.open.get_untracked().unwrap_or_default();
    let dialog = NodeRef::<leptos::html::Div>::new();
    let escape = move |ev: leptos::ev::KeyboardEvent| {
        if ev.key() == "Escape" {
            ev.prevent_default();
            ev.stop_propagation();
            adding.set(None);
        }
    };
    move || {
        let a = adding.get()?;
        Effect::new(move |_| {
            if let Some(el) = dialog.get()
                && let Ok(Some(first)) = el.query_selector("select")
                && let Ok(first) = first.dyn_into::<leptos::web_sys::HtmlElement>()
            {
                _ = first.focus();
            }
        });
        let kind = RwSignal::new(EventKind::Show);
        let scene = RwSignal::new(String::new());
        let object = RwSignal::new(String::new());
        let scenes = move || {
            studio
                .map(|s| {
                    s.collection.with(|c| {
                        c.as_ref()
                            .map(|c| {
                                c.listed_scenes()
                                    .filter(|s| s.variant_of.is_none())
                                    .map(|s| (s.scene_id.to_string(), s.name.clone()))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default()
                    })
                })
                .unwrap_or_default()
        };
        let options = move || {
            let k = kind.get();
            let on = SceneId::new(scene.get());
            studio
                .map(|s| {
                    s.collection.with(|c| {
                        c.as_ref()
                            .map(|c| objects(c, &on, &TimelineId::new(""), k))
                            .unwrap_or_default()
                    })
                })
                .unwrap_or_default()
        };
        // The first scene, then each list's first object, unless the one set is listed.
        Effect::new(move |_| {
            let list = scenes();
            if !list.iter().any(|(v, _)| v == &scene.get_untracked()) {
                scene.set(list.first().map(|(v, _)| v.clone()).unwrap_or_default());
            }
        });
        Effect::new(move |_| {
            let list = options();
            if !list.iter().any(|(v, _)| v == &object.get_untracked()) {
                object.set(list.first().map(|(v, _)| v.clone()).unwrap_or_default());
            }
        });
        let at_ms = a.at_ms;
        let track = a.track.clone();
        let add = move |_| {
            let built = action(
                kind.get_untracked(),
                &SceneId::new(scene.get_untracked()),
                &object.get_untracked(),
            );
            let Some(built) = built else {
                panel.refuse("Pick what the event acts on first.");
                return;
            };
            adding.set(None);
            let mut added = true;
            panel.set_show(&show_id(), |s| {
                added = edits::add_cue(s, track.as_deref(), at_ms, &built).is_some();
            });
            if !added {
                panel.refuse("The show has no room for another sequence track.");
            }
        };
        let (left, top) = place(a.x, a.y, 220.0);
        Some(view! {
            <div class="ctx-catcher" on:pointerdown=move |_| adding.set(None)></div>
            <div class="context-menu seq-event-editor show-event-editor" role="dialog" aria-label="Event"
                node_ref=dialog on:keydown=escape style:left=left style:top=top>
                <div class="ctx-head">{format!("Event at {}", super::time::clock(at_ms))}</div>
                <label class="seq-row">
                    <span>"What"</span>
                    <select on:change=move |ev| {
                        let n: usize = event_target_value(&ev).parse().unwrap_or(0);
                        kind.set(KINDS[n.min(KINDS.len() - 1)]);
                    }>
                        {KINDS.iter().enumerate().map(|(n, k)| {
                            let k = *k;
                            view! { <option value=n.to_string() selected=move || kind.get() == k>{k.label()}</option> }
                        }).collect_view()}
                    </select>
                </label>
                <Show when=move || needs_scene(kind.get())>
                    <label class="seq-row">
                        <span>"Scene"</span>
                        <select on:change=move |ev| scene.set(event_target_value(&ev))>
                            {move || scenes().into_iter().map(|(v, name)| {
                                let value = v.clone();
                                view! { <option value=v selected=move || scene.get() == value>{name}</option> }
                            }).collect_view()}
                        </select>
                    </label>
                </Show>
                <label class="seq-row">
                    <span>"Which"</span>
                    <select on:change=move |ev| object.set(event_target_value(&ev))>
                        {move || {
                            let list = options();
                            if list.is_empty() {
                                return view! { <option value="">"Nothing to pick"</option> }.into_any();
                            }
                            list.into_iter().map(|(v, name)| {
                                let value = v.clone();
                                view! { <option value=v selected=move || object.get() == value>{name}</option> }
                            }).collect_view().into_any()
                        }}
                    </select>
                </label>
                <div class="seq-editor-buttons">
                    <button type="button" on:click=move |_| adding.set(None)>"Cancel"</button>
                    <button type="button" class="primary" on:click=add>"Add"</button>
                </div>
            </div>
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_show_offers_neither_program_nor_play_as_an_event() {
        assert!(!KINDS.contains(&EventKind::Program));
        assert!(!KINDS.contains(&EventKind::Play));
        for k in EventKind::ALL {
            if k != EventKind::Program && k != EventKind::Play {
                assert!(KINDS.contains(&k), "{k:?} is offered");
            }
        }
    }

    #[test]
    fn only_scene_bound_kinds_ask_for_a_scene() {
        assert!(needs_scene(EventKind::Show));
        assert!(needs_scene(EventKind::Keyframe));
        assert!(needs_scene(EventKind::Restart));
        assert!(!needs_scene(EventKind::ChannelOn));
        assert!(!needs_scene(EventKind::Stop));
    }
}
