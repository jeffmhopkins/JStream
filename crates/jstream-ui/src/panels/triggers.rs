//! Keys, MIDI, data and audio triggers in the GUI:
//! the trigger list, the action picker, the MIDI trigger form (whose Learn takes the
//! next pad played or control moved), the data trigger form (a Bitwig scene selected
//! or launched, a Mod rising to a level, or any key and field), the audio trigger form
//! (the program mix, a bus or a source crossing a level), and Settings › Keys & MIDI,
//! which shows them together.
//!
//! Each key or trigger runs every action listed beside it, in order. The list shows
//! every trigger in the collection; "+ Action" on a row opens the picker, which names
//! every action a person binds (go live, record, outputs, scenes, items, channels,
//! sequences, sources) and adds it after what the trigger runs already. A chip's ✕
//! unbinds that one action, and Remove unbinds the trigger. The model is
//! [`crate::bindings`]; these components are what other panels reuse (the Mappings
//! panel's Triggers tab lists its keys and MIDI with [`TriggerList`]).

use crate::app::SessionContext;
use crate::bindings::{self, AudioForm, DataForm, DataPreset, Needs, Pick, When};
use crate::panels::learn::{KeyCapture, controls, moved, note_played, notes};
use crate::panels::number::{NumberField, into_draft};
use crate::store::Studio;
use jstream_control::protocol::{Action, MidiControlInfo, MidiNoteInfo, MotionMeasure, Trigger};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::time::Duration;

/// How often MIDI learn reads the inputs' latest controls.
const POLL: Duration = Duration::from_millis(150);
/// How many times MIDI learn reads before it gives up: 15 s.
const TRIES: u32 = 100;

/// The note under the MIDI form about JTunnel senders, whose MIDI runs triggers only
/// where the person allowed it.
pub const JTUNNEL_MIDI_NOTE: &str = "A JTunnel sender's MIDI runs triggers only when \"Use this sender's MIDI\" is on for it in Settings › JTunnel.";

/// The note under the data trigger form: a sender's data fires triggers only where its
/// state is used.
pub const JTUNNEL_DATA_NOTE: &str = "A JTunnel sender's data fires triggers only when \"Use this sender's state\" is on for it in Settings › JTunnel. What a field holds when JStream starts listening fires nothing.";

/// Settings › Keys & MIDI: every key and MIDI trigger in the project, with what each
/// runs, a filter, and "+ Key" and "+ MIDI trigger" to add one.
#[component]
pub fn KeysAndMidi() -> impl IntoView {
    let filter = RwSignal::new(String::new());
    // A new trigger being captured, then waiting for its first action.
    let adding = RwSignal::new(None::<Adding>);
    let fresh = move || match adding.get() {
        None => ().into_any(),
        Some(Adding::Key) => view! {
            <div class="trigger-new" role="group" aria-label="New key">
                <KeyCapture done=move |chord| {
                    adding.set(chord.map(|chord| Adding::Pick(When::Key(chord))));
                } />
            </div>
        }
        .into_any(),
        Some(Adding::Midi) => view! {
            <MidiTriggerForm
                done=move |trigger| adding.set(trigger.map(|t| Adding::Pick(When::Midi(t))))
            />
        }
        .into_any(),
        Some(Adding::Data) => view! {
            <DataTriggerForm
                done=move |trigger| adding.set(trigger.map(|t| Adding::Pick(When::Midi(t))))
            />
        }
        .into_any(),
        Some(Adding::Audio) => view! {
            <AudioTriggerForm
                done=move |trigger| adding.set(trigger.map(|t| Adding::Pick(When::Midi(t))))
            />
        }
        .into_any(),
        Some(Adding::Pick(when)) => {
            view! { <NewTrigger when=when done=move || adding.set(None) /> }.into_any()
        }
    };
    view! {
        <section class="prop-section keys-and-midi">
            <p class="settings-check-note">
                "Each key, MIDI or data trigger runs every action beside it, in order: one key can go live and switch the scene. Keys work while JStream has the focus, and in the desktop app anywhere when global hotkeys are on. A data trigger fires on a JTunnel sender's live data, such as a Bitwig scene launched, and an audio trigger when the sound crosses a level."
            </p>
            <div class="trigger-toolbar">
                <input
                    type="search"
                    class="trigger-filter"
                    aria-label="Find a key, pad or action"
                    placeholder="Find a key, pad or action"
                    prop:value=move || filter.get()
                    on:input=move |event| filter.set(event_target_value(&event))
                />
                <button type="button" on:click=move |_| adding.set(Some(Adding::Key))>"+ Key"</button>
                <button type="button" on:click=move |_| adding.set(Some(Adding::Midi))>"+ MIDI trigger"</button>
                <button type="button" on:click=move |_| adding.set(Some(Adding::Data))>"+ Data trigger"</button>
                <button type="button" on:click=move |_| adding.set(Some(Adding::Audio))>"+ Audio trigger"</button>
            </div>
            {fresh}
            <TriggerList filter=filter />
        </section>
    }
}

/// What "+ Key" or "+ MIDI trigger" is doing.
#[derive(Clone, Debug, PartialEq)]
enum Adding {
    /// Waiting for the key.
    Key,
    /// Filling in, or learning, the MIDI trigger.
    Midi,
    /// Filling in a live-data trigger.
    Data,
    /// Filling in an audio trigger.
    Audio,
    /// The trigger is chosen; its first action is being picked.
    Pick(When),
}

/// A trigger just chosen, with what it runs already (it may be bound) and the picker for
/// the action to add.
#[component]
fn NewTrigger(when: When, done: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let label = studio.collection.with_untracked(|c| {
        c.as_ref()
            .map_or_else(|| when.label(), |c| bindings::when_label(c, &when))
    });
    let note = {
        let when = when.clone();
        move || {
            studio
                .collection
                .with(|c| c.as_ref().and_then(|c| bindings::in_use(c, &when)))
        }
    };
    view! {
        <div class="trigger-new" role="group" aria-label=format!("Add an action to {label}")>
            <span class="trigger-when">{label.clone()}</span>
            {move || note().map(|note| view! { <span class="settings-check-note">{note}" · the action you pick runs after these."</span> })}
            <ActionPicker when=when done=done />
        </div>
    }
}

/// Every key and MIDI trigger in the collection whose label or actions hold `filter`,
/// each with the actions it runs as chips (✕ unbinds one), "+ Action" and Remove.
#[component]
pub fn TriggerList(
    /// Text a row's trigger or actions must hold; empty for every row.
    #[prop(into)]
    filter: Signal<String>,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    // The row whose picker is open.
    let open = RwSignal::new(None::<When>);
    let rows = move || {
        studio.collection.with(|c| {
            let Some(c) = c.as_ref() else {
                return Vec::new();
            };
            bindings::filtered(bindings::rows(c), c, &filter.get())
                .into_iter()
                .map(|row| {
                    let does: Vec<(Action, String)> = row
                        .does
                        .into_iter()
                        .map(|a| {
                            let text = bindings::describe(&a, c);
                            (a, text)
                        })
                        .collect();
                    let label = bindings::when_label(c, &row.when);
                    (row.when, label, does)
                })
                .collect::<Vec<_>>()
        })
    };
    let apply = move |edits: Vec<jstream_control::protocol::Edit>| {
        if let Some(s) = session.get() {
            studio.apply(&s, edits);
        }
    };
    move || {
        let rows = rows();
        if rows.is_empty() {
            let text = if filter.with(|f| f.trim().is_empty()) {
                "No key or MIDI trigger runs anything yet."
            } else {
                "Nothing matches."
            };
            return view! { <p class="placeholder">{text}</p> }.into_any();
        }
        view! {
            <ul class="trigger-list">
                {rows.into_iter().map(|(when, label, does)| {
                    let kind = match when { When::Key(_) => "key", When::Midi(_) => "midi" };
                    let chips = does.into_iter().map(|(action, text)| {
                        let unbind = when.unbind(Some(action));
                        let aria = format!("Stop {label} running {text}");
                        view! {
                            <li class="trigger-action">
                                <span>{text}</span>
                                <button
                                    type="button"
                                    class="icon-button"
                                    aria-label=aria
                                    title="Unbind this action"
                                    on:click=move |_| apply(vec![unbind.clone()])
                                >"✕"</button>
                            </li>
                        }
                    }).collect_view();
                    let (w_open, w_toggle, w_picker) = (when.clone(), when.clone(), when.clone());
                    let clear = when.unbind(None);
                    view! {
                        <li class="trigger-row" data-kind=kind>
                            <span class="trigger-when">{label.clone()}</span>
                            <ul class="trigger-does">{chips}</ul>
                            <span class="trigger-buttons">
                                <button
                                    type="button"
                                    aria-expanded=move || open.with(|o| o.as_ref() == Some(&w_open)).to_string()
                                    on:click=move |_| open.update(|o| {
                                        *o = if o.as_ref() == Some(&w_toggle) { None } else { Some(w_toggle.clone()) };
                                    })
                                >"+ Action"</button>
                                <button
                                    type="button"
                                    aria-label=format!("Remove {label}")
                                    on:click=move |_| apply(vec![clear.clone()])
                                >"Remove"</button>
                            </span>
                            {move || open.with(|o| o.as_ref() == Some(&w_picker)).then(|| {
                                view! { <ActionPicker when=w_picker.clone() done=move || open.set(None) /> }
                            })}
                        </li>
                    }
                }).collect_view()}
            </ul>
        }
        .into_any()
    }
}

/// Picks an action to bind to `when`, from every kind a person binds ([`Pick`]), with
/// its target and amount, and shows what it will run before Add. `done` runs after Add
/// or Cancel.
#[component]
pub fn ActionPicker(
    /// The trigger the picked action is added to.
    when: When,
    /// Runs after Add or Cancel.
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let pick = RwSignal::new(Pick::GoLive);
    let chosen = RwSignal::new(String::new());
    let amount = RwSignal::new(10.0_f64);
    // A set value goes from 0 to 100; an amount added may be negative.
    let put_amount = move |v: f64| {
        amount.set(if pick.get_untracked() == Pick::ChannelSet {
            v.max(0.0)
        } else {
            v
        });
    };
    let when = StoredValue::new(when);
    let choices = move || {
        let needs = pick.get().needs();
        studio.collection.with(|c| {
            c.as_ref()
                .map(|c| bindings::targets(c, needs))
                .unwrap_or_default()
        })
    };
    // The target: the one chosen while it is still offered, else the first offered.
    let target = move || {
        let choices = choices();
        let chosen = chosen.get();
        if choices.iter().any(|(id, _)| *id == chosen) {
            chosen
        } else {
            choices
                .into_iter()
                .next()
                .map(|(id, _)| id)
                .unwrap_or_default()
        }
    };
    let actions = move || {
        let (pick, target, amount) = (pick.get(), target(), amount.get());
        studio.collection.with(|c| {
            c.as_ref()
                .map(|c| pick.actions(c, &target, amount))
                .unwrap_or_default()
        })
    };
    let preview = move || {
        let actions = actions();
        if actions.is_empty() {
            return match pick.get() {
                Pick::GoLive => "Add a stream output first.".to_owned(),
                Pick::Record => "Add a recording output first.".to_owned(),
                Pick::ChannelNudge => "Nudge by an amount other than 0.".to_owned(),
                _ => "Nothing to pick in this project.".to_owned(),
            };
        }
        studio.collection.with(|c| {
            c.as_ref()
                .map(|c| {
                    actions
                        .iter()
                        .map(|a| bindings::describe(a, c))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default()
        })
    };
    let add = move || {
        let actions = actions();
        let edits = studio.collection.with_untracked(|c| {
            c.as_ref()
                .map(|c| when.with_value(|w| bindings::add_edits(c, w, actions)))
                .unwrap_or_default()
        });
        if !edits.is_empty()
            && let Some(s) = session.get()
        {
            studio.apply(&s, edits);
        }
        done();
    };
    let mut groups: Vec<&'static str> = Vec::new();
    for p in Pick::ALL {
        if !groups.contains(&p.group()) {
            groups.push(p.group());
        }
    }
    view! {
        <div class="action-picker" role="group" aria-label="Pick an action">
            <select
                aria-label="Action"
                on:change=move |event| {
                    if let Some(p) = Pick::from_key(&event_target_value(&event)) {
                        pick.set(p);
                        chosen.set(String::new());
                        amount.set(if p == Pick::ChannelSet { 100.0 } else { 10.0 });
                    }
                }
            >
                {groups.into_iter().map(|group| view! {
                    <optgroup label=group>
                        {Pick::ALL.into_iter().filter(|p| p.group() == group).map(|p| view! {
                            <option value=p.key() selected=move || pick.get() == p>{p.label()}</option>
                        }).collect_view()}
                    </optgroup>
                }).collect_view()}
            </select>
            {move || (pick.get().needs() != Needs::Nothing).then(|| view! {
                <select
                    aria-label="On"
                    on:change=move |event| chosen.set(event_target_value(&event))
                >
                    {move || {
                        let current = target();
                        choices().into_iter().map(|(id, name)| {
                            let selected = id == current;
                            view! { <option value=id selected=selected>{name}</option> }
                        }).collect_view()
                    }}
                </select>
            })}
            {move || (pick.get().needs() == Needs::ChannelAmount).then(|| view! {
                <span class="action-amount">
                    <NumberField
                        named=Signal::derive(move || if pick.get() == Pick::ChannelSet { "Value, in percent" } else { "Amount, in percent" }.to_owned())
                        unit="%"
                        value=Signal::derive(move || Some(amount.get()))
                        step=1.0
                        decimals=0
                        min=-100.0
                        max=100.0
                        send=move |v| {
                            put_amount(v);
                            true
                        }
                        live=into_draft(put_amount)
                    />
                </span>
            })}
            <span class="action-preview" aria-live="polite">{preview}</span>
            <button
                type="button"
                class="primary"
                prop:disabled=move || actions().is_empty()
                on:click=move |_| add()
            >"Add"</button>
            <button type="button" on:click=move |_| done()>"Cancel"</button>
        </div>
    }
}

/// A MIDI trigger, typed or learned: its kind (note, control change or program
/// change), number, channel and input. Learn takes the next control moved on any input.
/// `done` gets the trigger on Next, or `None` on Cancel.
#[component]
pub fn MidiTriggerForm(
    /// Gets the trigger on Next, or `None` on Cancel.
    done: impl Fn(Option<Trigger>) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let session = expect_context::<SessionContext>();
    let kind = RwSignal::new("note".to_owned());
    let number = RwSignal::new(36_u32);
    let channel = RwSignal::new(0_u32);
    let input = RwSignal::new(String::new());
    let learning = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let trigger =
        move || bindings::midi_trigger(&kind.get(), number.get(), channel.get(), &input.get());
    let take = move |heard: Heard| {
        let (k, n, c, i) = match heard {
            Heard::Control(control) => ("cc", control.controller, control.channel, control.input),
            Heard::Note(note) => ("note", note.note, note.channel, note.input),
        };
        kind.set(k.into());
        number.set(u32::from(n));
        channel.set(u32::from(c));
        input.set(i);
    };
    let learn = move || {
        let Some(s) = session.get() else {
            return;
        };
        problem.set(None);
        learning.set(true);
        spawn_local(async move {
            match controls(&s).await {
                Some(baseline) => {
                    let baseline = (baseline, notes(&s).await);
                    watch(s, learning, problem, baseline, take, TRIES);
                }
                None => {
                    learning.try_set(false);
                    problem.try_set(Some("This engine reads no MIDI.".into()));
                }
            }
        });
    };
    let number_input = |signal: RwSignal<u32>, label: &'static str, max: f64| {
        let put = move |v: f64| signal.set(v.round().clamp(0.0, max) as u32);
        view! {
            <NumberField
                named=Signal::stored(label.to_owned())
                value=Signal::derive(move || Some(f64::from(signal.get())))
                step=1.0
                decimals=0
                min=0.0
                max=max
                send=move |v| {
                    put(v);
                    true
                }
                live=into_draft(put)
            />
        }
    };
    view! {
        <div class="trigger-new midi-trigger-form" role="group" aria-label="New MIDI trigger">
            <select aria-label="MIDI message" on:change=move |event| kind.set(event_target_value(&event))>
                <option value="note" selected=move || kind.get() == "note">"Note"</option>
                <option value="cc" selected=move || kind.get() == "cc">"Control change"</option>
                <option value="program" selected=move || kind.get() == "program">"Program change"</option>
            </select>
            {number_input(number, "Number, 0 to 127", 127.0)}
            <span class="midi-channel">"Channel " {number_input(channel, "Channel, 1 to 16, 0 for any", 16.0)}</span>
            <input
                type="text"
                aria-label="Input, blank for any"
                placeholder="Any input"
                prop:value=move || input.get()
                on:input=move |event| input.set(event_target_value(&event))
            />
            <button
                type="button"
                aria-pressed=move || learning.get().to_string()
                on:click=move |_| if learning.get_untracked() { learning.set(false) } else { learn() }
            >{move || if learning.get() { "Play a pad or move a control…" } else { "Learn" }}</button>
            <button
                type="button"
                class="primary"
                prop:disabled=move || trigger().is_none()
                on:click=move |_| {
                    learning.set(false);
                    if let Some(t) = trigger() {
                        done(Some(t));
                    }
                }
            >"Next"</button>
            <button type="button" on:click=move |_| { learning.set(false); done(None); }>"Cancel"</button>
            <p class="settings-check-note">
                "A control change fires when it crosses the middle upward, so a button fires once per press. Learn takes the next pad played or knob, fader or button moved. "
                {JTUNNEL_MIDI_NOTE}
            </p>
            {move || problem.get().map(|why| view! { <p class="problem" role="alert">{why}</p> })}
        </div>
    }
}

/// A live-data trigger: a preset (a Bitwig scene selected or launched, a Mod
/// rising to a level) or any key and field, the sender, and when it fires. `done` gets
/// the trigger on Next, or `None` on Cancel.
#[component]
pub fn DataTriggerForm(
    /// Gets the trigger on Next, or `None` on Cancel.
    done: impl Fn(Option<Trigger>) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let preset = RwSignal::new(DataPreset::SceneLaunched);
    let form = RwSignal::new(DataPreset::SceneLaunched.fill());
    let input = RwSignal::new(String::new());
    let trigger = move || form.with(|f| bindings::data_trigger(&input.get(), f));
    let set = move |change: fn(&mut DataForm, String), event: leptos::ev::Event| {
        let text = event_target_value(&event);
        form.update(|f| change(f, text));
    };
    let pick = move |event: leptos::ev::Event| {
        if let Some(p) = DataPreset::from_id(&event_target_value(&event)) {
            preset.set(p);
            form.set(p.fill());
        }
    };
    let is_mod = move || preset.get() == DataPreset::ModAbove;
    let put_mod = move |v: f64| {
        let n = v
            .round()
            .clamp(1.0, f64::from(crate::panels::data_read::MOD_SLOTS)) as u8;
        form.update(|f| f.field = format!("values.{}", n - 1));
    };
    let put_level = move |v: f64| form.update(|f| f.value = v.to_string());
    let typed = move || preset.get() == DataPreset::Custom;
    view! {
        <div class="trigger-new data-trigger-form" role="group" aria-label="New data trigger">
            <select aria-label="Data trigger preset" on:change=pick>
                {DataPreset::ALL.map(|p| view! {
                    <option value=p.id() selected=move || preset.get() == p>{p.label()}</option>
                })}
            </select>
            <input
                type="text"
                aria-label="Sender, blank for any"
                placeholder="Any sender"
                prop:value=move || input.get()
                on:input=move |event| input.set(event_target_value(&event))
            />
            <Show when=is_mod>
                <span class="data-mod">"Mod "
                    <NumberField
                        named=Signal::stored("Mod, 1 to 32".to_owned())
                        value=Signal::derive(move || Some(f64::from(form.with(|f| bindings::data_mod(f).unwrap_or(1)))))
                        step=1.0
                        decimals=0
                        min=1.0
                        max=f64::from(crate::panels::data_read::MOD_SLOTS)
                        send=move |v| {
                            put_mod(v);
                            true
                        }
                        live=into_draft(put_mod)
                    />
                </span>
            </Show>
            <Show when=typed>
                <input
                    type="text"
                    aria-label="Key"
                    placeholder="Key, such as track/*"
                    prop:value=move || form.with(|f| f.key.clone())
                    on:input=move |event| set(|f, v| f.key = v, event)
                />
                <input
                    type="text"
                    aria-label="Field, blank for the whole message"
                    placeholder="Field, such as playing"
                    prop:value=move || form.with(|f| f.field.clone())
                    on:input=move |event| set(|f, v| f.field = v, event)
                />
            </Show>
            <select aria-label="Fires when" on:change=move |event| set(bindings::fires_when, event)>
                {[("equals", "Equals"), ("changes", "Changes"), ("rises", "Rises to"), ("falls", "Falls below")].map(|(id, label)| view! {
                    <option value=id selected=move || form.with(|f| f.on == id)>{label}</option>
                })}
            </select>
            // Equals compares the field's text, so its value is typed; a level is a number.
            <Show when=move || form.with(|f| f.on == "equals")>
                <input
                    type="text"
                    aria-label="Value"
                    prop:value=move || form.with(|f| f.value.clone())
                    on:input=move |event| set(|f, v| f.value = v, event)
                />
            </Show>
            <Show when=move || form.with(|f| f.on == "rises" || f.on == "falls")>
                <NumberField
                    named=Signal::stored("Level".to_owned())
                    value=Signal::derive(move || Some(form.with(|f| f.value.trim().parse::<f64>().unwrap_or(0.0))))
                    step=0.01
                    decimals=3
                    min=-1_000_000.0
                    max=1_000_000.0
                    send=move |v| {
                        put_level(v);
                        true
                    }
                    live=into_draft(put_level)
                />
            </Show>
            <button
                type="button"
                class="primary"
                prop:disabled=move || trigger().is_err()
                on:click=move |_| {
                    if let Ok(t) = trigger() {
                        done(Some(t));
                    }
                }
            >"Next"</button>
            <button type="button" on:click=move |_| done(None)>"Cancel"</button>
            <p class="settings-check-note">
                {move || match trigger() {
                    Ok(t) => format!("Fires on {t}. "),
                    Err(why) => format!("{why} "),
                }}
                {move || preset.get().hint()}
                " "
                {JTUNNEL_DATA_NOTE}
            </p>
        </div>
    }
}

/// An audio trigger: what it hears (the program mix, a bus or a source with audio), what
/// it follows (level, peak, beat or a band), and the level in dBFS it rises to or falls
/// below. `done` gets the trigger on Next, or `None` on Cancel.
#[component]
pub fn AudioTriggerForm(
    /// Gets the trigger on Next, or `None` on Cancel.
    done: impl Fn(Option<Trigger>) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let form = RwSignal::new(AudioForm::default());
    let trigger = move || form.with(bindings::audio_trigger);
    let options = move || {
        studio.collection.with(|c| {
            c.as_ref()
                .map(crate::panels::audio_read::heard_options)
                .unwrap_or_default()
        })
    };
    let band = move || form.with(|f| f.measure == MotionMeasure::Band);
    let put_low = move |v: f64| form.update(|f| f.band.0 = v.round().clamp(20.0, 20_000.0) as u16);
    let put_high = move |v: f64| form.update(|f| f.band.1 = v.round().clamp(20.0, 20_000.0) as u16);
    let put_level = move |v: f64| form.update(|f| f.level_db = v);
    view! {
        <div class="trigger-new audio-trigger-form" role="group" aria-label="New audio trigger">
            <select
                aria-label="Hears"
                on:change=move |event| {
                    let heard = event_target_value(&event);
                    form.update(|f| f.heard = heard);
                }
            >
                {move || options().into_iter().map(|(value, name)| {
                    let current = value.clone();
                    view! {
                        <option value=value selected=move || form.with(|f| f.heard == current)>{name}</option>
                    }
                }).collect_view()}
            </select>
            <select
                aria-label="Follows"
                on:change=move |event| {
                    let picked = event_target_value(&event);
                    if let Some((measure, _)) = crate::panels::motion::MEASURES
                        .iter()
                        .find(|(_, name)| *name == picked)
                    {
                        form.update(|f| f.measure = *measure);
                    }
                }
            >
                {crate::panels::motion::MEASURES.map(|(measure, name)| view! {
                    <option value=name selected=move || form.with(|f| f.measure == measure)>{name}</option>
                })}
            </select>
            <Show when=band>
                <NumberField
                    named=Signal::stored("Lowest frequency".to_owned())
                    unit="Hz"
                    value=Signal::derive(move || Some(f64::from(form.with(|f| f.band.0))))
                    step=10.0
                    decimals=0
                    min=20.0
                    max=20_000.0
                    send=move |v| {
                        put_low(v);
                        true
                    }
                    live=into_draft(put_low)
                />
                <NumberField
                    named=Signal::stored("Highest frequency".to_owned())
                    unit="Hz"
                    value=Signal::derive(move || Some(f64::from(form.with(|f| f.band.1))))
                    step=10.0
                    decimals=0
                    min=20.0
                    max=20_000.0
                    send=move |v| {
                        put_high(v);
                        true
                    }
                    live=into_draft(put_high)
                />
            </Show>
            <select
                aria-label="Fires when"
                on:change=move |event| {
                    let rises = event_target_value(&event) == "rises";
                    form.update(|f| f.rises = rises);
                }
            >
                <option value="rises" selected=move || form.with(|f| f.rises)>"Rises to"</option>
                <option value="falls" selected=move || form.with(|f| !f.rises)>"Falls below"</option>
            </select>
            <NumberField
                named=Signal::stored("Level".to_owned())
                unit="dBFS"
                value=Signal::derive(move || Some(form.with(|f| f.level_db)))
                step=1.0
                decimals=1
                min=f64::from(jstream_control::protocol::AUDIO_TRIGGER_FLOOR_DB)
                max=0.0
                send=move |v| {
                    put_level(v);
                    true
                }
                live=into_draft(put_level)
            />
            <button
                type="button"
                class="primary"
                prop:disabled=move || trigger().is_err()
                on:click=move |_| {
                    if let Ok(t) = trigger() {
                        done(Some(t));
                    }
                }
            >"Next"</button>
            <button type="button" on:click=move |_| done(None)>"Cancel"</button>
            <p class="settings-check-note">
                {move || match trigger() {
                    Ok(t) => studio.collection.with(|c| {
                        let label = c
                            .as_ref()
                            .and_then(|c| bindings::audio_label(c, &t))
                            .unwrap_or_else(|| t.to_string());
                        format!("Fires on {label}. ")
                    }),
                    Err(why) => format!("{why} "),
                }}
                {AUDIO_NOTE}
            </p>
        </div>
    }
}

/// The note under the audio trigger form.
pub const AUDIO_NOTE: &str = "It fires when the sound crosses the level and lets go when it crosses back, so a held action holds while it stays loud. Beat reads 0 dBFS on each beat. What it hears when JStream starts listening fires nothing.";

/// What MIDI learn heard first: a control moved or a note played.
enum Heard {
    /// A control change.
    Control(MidiControlInfo),
    /// A note-on (`midi.last_notes`).
    Note(MidiNoteInfo),
}

/// Reads the controls and notes after [`POLL`] and hands `take` the first note played or
/// control moved since `baseline`, or reads again, `tries` more times, while `learning`
/// holds.
fn watch(
    session: crate::session::Session,
    learning: RwSignal<bool>,
    problem: RwSignal<Option<String>>,
    baseline: (Vec<MidiControlInfo>, Vec<MidiNoteInfo>),
    take: impl Fn(Heard) + Copy + 'static,
    tries: u32,
) {
    set_timeout(
        move || {
            spawn_local(async move {
                if learning.try_get_untracked() != Some(true) {
                    return;
                }
                let now = controls(&session).await.unwrap_or_default();
                let played = notes(&session).await;
                if learning.try_get_untracked() != Some(true) {
                    return;
                }
                let heard = note_played(&baseline.1, &played)
                    .map(Heard::Note)
                    .or_else(|| moved(&baseline.0, &now).map(Heard::Control));
                if let Some(heard) = heard {
                    take(heard);
                    learning.try_set(false);
                } else if tries == 0 {
                    learning.try_set(false);
                    problem.try_set(Some(
                        "No pad played and no control moved. Type the trigger instead.".into(),
                    ));
                } else {
                    watch(session, learning, problem, baseline, take, tries - 1);
                }
            });
        },
        POLL,
    );
}
