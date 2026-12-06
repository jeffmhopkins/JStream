//! The control button beside a live setting or a fader, and its menu. A
//! right-click on the setting opens the same menu
//! ([`row_context`]). The menu offers Map control… (the dialog in `map_control.rs`),
//! Learn, what the setting is mapped to already with a learned control's smoothing,
//! Edit mapping…, Open channel, Bypass and Remove, then Copy value, Paste value and Add
//! to sequence. A list setting is mapped by the place of an option, from 0 to the last.
//!
//! Learn listens for the first MIDI control or JTunnel Mod that moves and binds it over
//! the setting's whole range (a fader's over -60 to +6 dB) with `binding.set_value`. A
//! binding the button made is named after its target ([`learn_id`]), so mapping again
//! replaces it.

use crate::app::SessionContext;
use crate::icons::Icon;
use crate::store::{Studio, query};
use jstream_control::protocol::{
    Chord, Edit, Finite32, MidiControlInfo, MidiNoteInfo, MotionCurve, MotionKind,
    MotionMidiControl, ParamDescriptor, ParamType, Query, QueryResult, TimelineId, ValueBinding,
    ValueTarget,
};
use leptos::prelude::*;

/// The throw a learned fader gets, in dB: wide enough to fade out, short of the top.
pub const FADER_THROW: (f64, f64) = (-60.0, 6.0);
/// The range of a switch (a `bool` setting, a mute, a placement's visibility): on at one
/// half or more.
pub const SWITCH: (f64, f64) = (0.0, 1.0);

/// What owns the settings a form shows, for the learn button beside each.
#[derive(Clone, Debug, PartialEq)]
pub enum LearnOwner {
    /// A source's own settings.
    Source(jstream_control::protocol::SourceId),
    /// A filter's settings.
    Filter(
        jstream_control::protocol::FilterOwner,
        jstream_control::protocol::FilterId,
    ),
}

impl LearnOwner {
    /// The value target of its setting `param`.
    pub fn target(&self, param: &str) -> ValueTarget {
        match self {
            LearnOwner::Source(source_id) => ValueTarget::SourceSetting {
                source_id: source_id.clone(),
                param: param.to_owned(),
            },
            LearnOwner::Filter(owner, filter_id) => ValueTarget::FilterSetting {
                owner: owner.clone(),
                filter_id: filter_id.clone(),
                param: param.to_owned(),
            },
        }
    }
}

/// The range a learned binding maps a controller onto for `param`, or `None` when
/// `param` takes no controller: a `live` number with both ends, or a `bool`.
pub fn param_range(param: &ParamDescriptor) -> Option<(f64, f64)> {
    if !param.live {
        return None;
    }
    match &param.ty {
        ParamType::Int {
            min: Some(min),
            max: Some(max),
            ..
        } => Some((*min as f64, *max as f64)),
        ParamType::Float {
            min: Some(min),
            max: Some(max),
            ..
        } => Some((*min, *max)),
        ParamType::Bool => Some((0.0, 1.0)),
        // A list takes the index of an option, from 0.
        ParamType::Enum { options } if !options.is_empty() => {
            Some((0.0, (options.len() - 1) as f64))
        }
        _ => None,
    }
}

/// [`param_range`], or for a `live` number with one end or none, a nominal range and
/// the [`OpenRange`] it lies in: a hundred steps (one, for a number with no step; a
/// hundred, for a whole number with none) up from its low end, down from its high end,
/// or around its default.
pub fn param_reach(param: &ParamDescriptor) -> Option<((f64, f64), Option<OpenRange>)> {
    if let Some(range) = param_range(param) {
        return Some((range, None));
    }
    if !param.live {
        return None;
    }
    let (min, max, span, unit) = match &param.ty {
        ParamType::Int {
            min,
            max,
            step,
            unit,
        } => (
            min.map(|v| v as f64),
            max.map(|v| v as f64),
            step.map_or(100.0, |s| s as f64 * 100.0),
            unit,
        ),
        ParamType::Float {
            min,
            max,
            step,
            unit,
        } => (*min, *max, step.map_or(1.0, |s| s * 100.0), unit),
        _ => return None,
    };
    let range = match (min, max) {
        (Some(min), _) => (min, min + span),
        (None, Some(max)) => (max - span, max),
        (None, None) => {
            let at = param.default.as_f64().unwrap_or(0.0);
            (at - span / 2.0, at + span / 2.0)
        }
    };
    let open = OpenRange {
        limits: (min.unwrap_or(-OPEN_LIMIT), max.unwrap_or(OPEN_LIMIT)),
        unit: unit.clone().unwrap_or_default(),
    };
    Some((range, Some(open)))
}

/// How far a mapping may take a number with no end that way.
const OPEN_LIMIT: f64 = 1e9;

/// The ID the button names a binding of `target` with: `learn_` and a hash of the
/// target, so each target has one and learning again replaces it.
pub fn learn_id(target: &ValueTarget) -> String {
    // FNV-1a over the target's wire form: stable across runs and builds.
    let text = serde_json::to_string(target).unwrap_or_default();
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("learn_{hash:016x}")
}

/// The control in `now` that moved since `baseline`: the first input whose count grew,
/// or that wasn't there before.
pub fn moved(baseline: &[MidiControlInfo], now: &[MidiControlInfo]) -> Option<MidiControlInfo> {
    now.iter()
        .find(|control| {
            baseline
                .iter()
                .find(|before| before.input == control.input)
                .is_none_or(|before| control.count > before.count)
        })
        .cloned()
}

/// How long an input follows its source over (`smoothing_ms`), for the kinds that read a
/// control, live data or a channel; `None` for any other.
pub fn smoothing_of(input: &MotionKind) -> Option<u32> {
    match input {
        MotionKind::Midi { smoothing_ms, .. }
        | MotionKind::Data { smoothing_ms, .. }
        | MotionKind::Channel { smoothing_ms, .. } => Some(*smoothing_ms),
        _ => None,
    }
}

/// Sets `input`'s smoothing to `ms`, for the kinds [`smoothing_of`] reads.
pub fn set_smoothing(input: &mut MotionKind, ms: u32) {
    match input {
        MotionKind::Midi { smoothing_ms, .. }
        | MotionKind::Data { smoothing_ms, .. }
        | MotionKind::Channel { smoothing_ms, .. } => *smoothing_ms = ms,
        _ => {}
    }
}

/// The binding of `control` to `target` over `range`, named [`learn_id`].
pub fn learned(control: &MidiControlInfo, target: &ValueTarget, range: (f64, f64)) -> ValueBinding {
    let end = |v: f64| Finite32::new(v as f32).unwrap_or(Finite32::ZERO);
    ValueBinding {
        enabled: true,
        mode: jstream_control::protocol::MappingMode::Replace,
        binding_id: learn_id(target),
        input: MotionKind::Midi {
            control: MotionMidiControl::Cc,
            controller: Some(control.controller),
            channel: Some(control.channel),
            input: crate::jtunnel::bound_input(&control.input),
            smoothing_ms: 50,
            curve: MotionCurve::Linear,
            from: end(range.0),
            to: end(range.1),
        },
        target: target.clone(),
        amount: None,
    }
}

/// What a binding reads, as the button shows it: `CC 7`, `Bend`, `Pressure`, `Mod 3`,
/// `Audio` or `Data`.
pub fn short_name(binding: &ValueBinding) -> String {
    match &binding.input {
        MotionKind::Midi {
            control: MotionMidiControl::Cc,
            controller: Some(n),
            ..
        } => format!("CC {n}"),
        MotionKind::Midi {
            control: MotionMidiControl::PitchBend,
            ..
        } => "Bend".into(),
        MotionKind::Midi { .. } => "Pressure".into(),
        MotionKind::Audio { .. } => "Audio".into(),
        other => match crate::live_sources::mod_of(other) {
            Some((_, slot)) => format!("Mod {}", slot + 1),
            None => "Data".into(),
        },
    }
}

/// What a binding reads, in full, for the button's tooltip.
pub fn long_name(binding: &ValueBinding) -> String {
    match &binding.input {
        MotionKind::Midi { channel, input, .. } => {
            let on = channel.map_or("any channel".to_owned(), |c| format!("channel {c}"));
            let from = input.as_deref().unwrap_or("any input");
            format!(
                "{} on {on} from {from} drives this. Click to unbind it.",
                short_name(binding)
            )
        }
        kind @ MotionKind::Data { input, .. } if crate::live_sources::mod_of(kind).is_some() => {
            format!(
                "{} from {} drives this. Click to unbind it.",
                short_name(binding),
                input.as_deref().unwrap_or("any sender")
            )
        }
        MotionKind::Data {
            input, key, field, ..
        } => format!(
            "Field `{field}` of `{key}` from {} drives this. Click to unbind it.",
            input.as_deref().unwrap_or("any sender")
        ),
        MotionKind::Audio { .. } => "An audio level drives this. Click to unbind it.".into(),
        _ => "A binding drives this. Click to unbind it.".into(),
    }
}

/// The note in `now` played since `baseline`: the first input whose note count grew, or
/// that wasn't there before.
pub fn note_played(baseline: &[MidiNoteInfo], now: &[MidiNoteInfo]) -> Option<MidiNoteInfo> {
    now.iter()
        .find(|note| {
            baseline
                .iter()
                .find(|before| before.input == note.input)
                .is_none_or(|before| note.count > before.count)
        })
        .cloned()
}

/// Each input's latest note-on, or empty when the engine answers none (one older than
/// 0.189 has no `midi.last_notes`).
pub(crate) async fn notes(session: &crate::session::Session) -> Vec<MidiNoteInfo> {
    match query(session, Query::MidiLastNotes).await {
        Ok(QueryResult::MidiLastNotes { notes }) => notes,
        _ => Vec::new(),
    }
}

/// Each input's latest control change, or `None` when the engine answers none.
pub(crate) async fn controls(session: &crate::session::Session) -> Option<Vec<MidiControlInfo>> {
    match query(session, Query::MidiLastControls).await {
        Ok(QueryResult::MidiLastControls { controls }) => Some(controls),
        _ => None,
    }
}

/// The binding of channel `channel_id` to `target` over `range`, named [`learn_id`]:
/// the setting follows the channel, mapped onto `range`.
pub fn follows(channel_id: &str, target: &ValueTarget, range: (f64, f64)) -> ValueBinding {
    let end = |v: f64| Finite32::new(v as f32).unwrap_or(Finite32::ZERO);
    ValueBinding {
        enabled: true,
        mode: jstream_control::protocol::MappingMode::Replace,
        binding_id: learn_id(target),
        input: MotionKind::Channel {
            channel_id: channel_id.to_owned(),
            smoothing_ms: 0,
            curve: MotionCurve::Linear,
            from: end(range.0),
            to: end(range.1),
        },
        target: target.clone(),
        amount: None,
    }
}

/// A learned MIDI control as a channel's input, reading over the channel's whole 0 to 1
/// (the binding mapped it onto the setting's range); `None` for any other input.
pub fn carried(input: MotionKind) -> Option<MotionKind> {
    match input {
        MotionKind::Midi {
            control,
            controller,
            channel,
            input,
            smoothing_ms,
            curve,
            ..
        } => Some(MotionKind::Midi {
            control,
            controller,
            channel,
            input,
            smoothing_ms,
            curve,
            from: Finite32::ZERO,
            to: Finite32::ONE,
        }),
        _ => None,
    }
}

/// Where `value` sits in `range`, 0 to 1: a new channel's default, so the setting
/// doesn't move when it starts following it.
pub fn fraction(value: f64, range: (f64, f64)) -> f32 {
    let span = range.1 - range.0;
    if span.abs() < f64::EPSILON {
        return 0.0;
    }
    (((value - range.0) / span).clamp(0.0, 1.0)) as f32
}

/// A button that takes the next key pressed while it has the focus, which it takes at
/// once: `done` gets the chord, or `None` on Escape or once the focus leaves. The key
/// is the capture's, so no hotkey runs.
#[component]
pub fn KeyCapture(
    /// Takes the chord pressed, or `None` when the capture ends without one.
    done: impl Fn(Option<Chord>) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let finished = StoredValue::new(false);
    let finish = move |chord: Option<Chord>| {
        if finished.try_get_value() == Some(false) {
            finished.set_value(true);
            done(chord);
        }
    };
    let button = NodeRef::<leptos::html::Button>::new();
    button.on_load(|b| {
        request_animation_frame(move || {
            let _ = b.focus();
        });
    });
    let on_key = move |event: leptos::ev::KeyboardEvent| {
        event.stop_propagation();
        event.prevent_default();
        if event.key() == "Escape" {
            finish(None);
            return;
        }
        if let Some(chord) = crate::hotkeys::of_event(&event) {
            finish(Some(chord));
        }
    };
    view! {
        <button
            type="button"
            class="menuitem key-capture"
            node_ref=button
            on:keydown=on_key
            on:blur=move |_| finish(None)
        >
            <span class="ctx-check"></span>
            <span class="ctx-label">"Press a key…"</span>
            <span class="hint">"Esc cancels"</span>
        </button>
    }
}

/// The value Copy value took from a setting's control menu, which Paste value gives
/// another. Held by the page, in the setting's own unit. The shell provides it.
#[derive(Clone, Copy)]
pub struct ValueClipboard(pub RwSignal<Option<f64>>);

impl ValueClipboard {
    /// Nothing copied.
    pub fn new() -> Self {
        ValueClipboard(RwSignal::new(None))
    }
}

impl Default for ValueClipboard {
    fn default() -> Self {
        Self::new()
    }
}

/// The value Paste value gives a setting over `range` (or within `limits`, for one with
/// no range of its own): `copied` kept within them, and for a switch (`0` to `1`, `whole`)
/// rounded to off or on.
pub fn pasted(copied: f64, limits: (f64, f64), whole: bool) -> f64 {
    let v = copied.clamp(limits.0.min(limits.1), limits.0.max(limits.1));
    if whole { v.round() } else { v }
}

/// A setting with no range of its own (a number with one end, or none): the range its
/// control button is given is only nominal, what a learned control spans at first and
/// what a whole mapping-mode drag reaches, so the button tells amounts in the setting's
/// unit and lets a mapping go anywhere within `limits`.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenRange {
    /// The lowest and highest the setting takes.
    pub limits: (f64, f64),
    /// Its unit (`dB`), or nothing for a plain number.
    pub unit: String,
}

/// A right-click on a setting's row, for the control button of that row: the button's
/// `data-learn` ID and where the pointer was. The shell provides it; each button opens
/// its menu there when the ID is its own.
#[derive(Clone, Copy)]
pub struct ControlMenuAt(pub RwSignal<Option<(String, f64, f64)>>);

impl ControlMenuAt {
    /// No right-click waiting.
    pub fn new() -> Self {
        ControlMenuAt(RwSignal::new(None))
    }
}

impl Default for ControlMenuAt {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a right-click on an element with this tag and `type` keeps the browser's own
/// menu: a field of free text, where copy and paste live.
fn keeps_own_menu(tag: &str, ty: &str) -> bool {
    match tag.to_ascii_lowercase().as_str() {
        "textarea" => true,
        "input" => matches!(ty, "" | "text" | "search" | "url" | "password" | "email"),
        _ => false,
    }
}

/// Hands a right-click to the control button of the setting it landed on, and says
/// whether it did. The setting is the nearest element around the click that holds
/// exactly one control button as its own child, looked for no further out than the
/// panel or dialog. A right-click in a field of free text is left to the browser, and
/// so is one that something nearer the click has handled.
pub fn row_context(at: ControlMenuAt, event: &leptos::ev::MouseEvent) -> bool {
    use leptos::wasm_bindgen::JsCast;
    // Something nearer the click has answered it already.
    if event.default_prevented() {
        return false;
    }
    let Some(el) = event
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return false;
    };
    // A field of free text keeps the browser's menu. A number field is not one, though
    // its input is typed as text: a right-click on the number maps the setting.
    let marked = matches!(el.closest("[data-map], .number-field"), Ok(Some(_)));
    if !marked
        && keeps_own_menu(
            &el.tag_name(),
            &el.get_attribute("type").unwrap_or_default(),
        )
    {
        return false;
    }
    let Some(id) = crate::panels::mapping_mode::setting_at(el) else {
        return false;
    };
    event.prevent_default();
    // In the page's CSS pixels, where the menu is placed, at any UI scale.
    let (x, y) = crate::ui_scale::pointer(event);
    at.0.set(Some((id, x, y)));
    true
}

/// A mapping's amount as the control button shows it: during a drag, or the armed
/// source's mapping.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    /// The mapping's ends.
    ends: (f32, f32),
    /// Whether it overrides the setting rather than adds to it.
    overrides: bool,
    /// Whether it reaches either way from a centre.
    centred: bool,
}

/// What the control menu shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Menu {
    /// The menu, at a point in the window.
    Open(f64, f64),
    /// Learn, listening for what moves, at a point in the window.
    Learn(f64, f64),
    /// The sequences to add a lane to, at a point in the window.
    Sequence(f64, f64),
}

/// The control button for `target`, mapping a controller or a channel onto `range`:
/// one menu to learn a MIDI control, make a channel, follow one
/// or remove the control. Once the setting follows a channel, the button shows its name.
#[component]
pub fn Learn(
    /// The setting a learned control drives.
    target: ValueTarget,
    /// What the control's lowest and highest map onto, in the setting's unit.
    range: (f64, f64),
    /// The setting's name, which a channel made from it takes.
    #[prop(optional, into)]
    label: Option<String>,
    /// The setting's value now, so a channel made from it starts there.
    #[prop(optional, into)]
    current: Option<Signal<Option<f64>>>,
    /// Sets the setting to a value in its unit, which Paste value calls; without it the
    /// menu offers no Paste value.
    #[prop(optional, into)]
    set: Option<Callback<f64>>,
    /// Whether the setting takes whole numbers only (a switch, or an integer).
    #[prop(optional)]
    whole: bool,
    /// Set for a setting with no range of its own: `range` is then nominal.
    #[prop(optional)]
    open: Option<OpenRange>,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let target = StoredValue::new(target);
    let label = StoredValue::new(label.unwrap_or_else(|| "Control".into()));
    let learning = RwSignal::new(false);
    let menu = RwSignal::new(None::<Menu>);
    let own_id = target.with_value(learn_id);
    // How far a mapping may take the setting, and how its amount is told.
    let limits = open.as_ref().map_or(range, |o| o.limits);
    let scale = StoredValue::new(
        open.map_or(crate::panels::mapping_mode::Scale::Share(range), |o| {
            crate::panels::mapping_mode::Scale::Unit(o.unit)
        }),
    );
    // A right-click on this setting's row opens the menu where the pointer was.
    if let Some(at) = use_context::<ControlMenuAt>() {
        let own_id = own_id.clone();
        Effect::new(move |_| {
            if let Some((id, x, y)) = at.0.get()
                && id == own_id
            {
                at.0.set(None);
                learning.set(false);
                menu.set(Some(Menu::Open(x, y)));
            }
        });
    }
    let map_dialog = use_context::<crate::panels::map_control::MapControlDialog>();
    let map_control = move || {
        menu.set(None);
        if let Some(dialog) = map_dialog {
            dialog
                .0
                .set(Some(crate::panels::map_control::MapControlRequest {
                    target: crate::panels::map_target::MapTarget::Value(target.get_value()),
                    range,
                    limits,
                    label: label.get_value(),
                    current: current.and_then(|c| c.get_untracked()),
                    stored: None,
                    also: Vec::new(),
                }));
        }
    };
    // "+ Mapping" picked this setting: its dialog opens.
    if let Some(pick) = use_context::<crate::panels::mapping_mode::MapPick>() {
        let own_id = own_id.clone();
        Effect::new(move |_| {
            if pick.picked.with(|p| p.as_deref() == Some(own_id.as_str())) {
                pick.picked.set(None);
                map_control();
            }
        });
    }
    // The control button, which the menus give the focus back to when the keyboard
    // closes them.
    let opener = NodeRef::<leptos::html::Button>::new();
    let close = move || {
        menu.set(None);
        if let Some(button) = opener.get_untracked() {
            _ = button.focus();
        }
    };
    let menu_keys = crate::menu::keys(close);
    // Copy value and Paste value: the page's own clipboard, so a value goes from one
    // setting to another without asking the browser for the system's.
    let clipboard = use_context::<ValueClipboard>();
    let copy_value = move || {
        menu.set(None);
        if let (Some(clip), Some(v)) = (clipboard, current.and_then(|c| c.get_untracked())) {
            clip.0.set(Some(v));
        }
    };
    let paste_value = move || {
        menu.set(None);
        if let (Some(clip), Some(set)) = (clipboard, set)
            && let Some(v) = clip.0.get_untracked()
        {
            set.run(pasted(v, limits, whole));
        }
    };
    let can_copy = move || current.is_some_and(|c| c.get().is_some()) && clipboard.is_some();
    let can_paste = move || set.is_some() && clipboard.is_some_and(|c| c.0.get().is_some());
    let copied_text = move || {
        clipboard
            .and_then(|c| c.0.get())
            .map(|v| crate::panels::number::format_number(v, 2, false))
    };
    // Every mapping onto the setting, and the one the button shows: the override, or
    // else the first offset.
    let all = move || {
        studio.collection.with(|c| {
            c.as_ref().map_or_else(Vec::new, |c| {
                target.with_value(|t| {
                    c.value_bindings
                        .iter()
                        .filter(|b| &b.target == t)
                        .cloned()
                        .collect()
                })
            })
        })
    };
    let bound = move || {
        let all: Vec<ValueBinding> = all();
        all.iter()
            .find(|b| b.mode.is_replace())
            .or(all.first())
            .cloned()
    };
    let map_target = move || crate::panels::map_target::MapTarget::Value(target.get_value());
    let channel = move || {
        bound().and_then(|b| match b.input {
            MotionKind::Channel { channel_id, .. } => Some(channel_id),
            _ => None,
        })
    };
    // Mapping mode: a drag on this setting's row maps the armed source onto it by an
    // amount, shown while the drag is under way and written once when it ends.
    let mode = use_context::<crate::panels::mapping_mode::MappingMode>();
    let preview = RwSignal::new(None::<Shown>);
    // The armed source's mapping onto this setting, if it has one, and its ends.
    let armed_mapping = move || {
        let armed = mode?.armed.get()?;
        all()
            .into_iter()
            .find(|b| crate::panels::map_control::same_source(&b.input, &armed.reader))
    };
    let armed_shown = move || {
        let b = armed_mapping()?;
        let ends = crate::panels::map_control::ends(&b.input)?;
        let overrides = b.mode.is_replace();
        Some(Shown {
            ends,
            overrides,
            centred: !overrides && crate::panels::mapping_mode::is_centred(ends),
        })
    };
    if let Some(mode) = mode {
        let own_id = own_id.clone();
        Effect::new(move |_| {
            let drag = mode.drag.get();
            let Some(drag) = drag.filter(|d| d.setting == own_id) else {
                preview.set(None);
                return;
            };
            let Some(armed) = mode.armed.get_untracked() else {
                return;
            };
            let previous = untrack(armed_mapping);
            let existing = previous
                .as_ref()
                .and_then(|b| crate::panels::map_control::ends(&b.input));
            // An override the source has already keeps its start and stays in range. A
            // drag otherwise makes or moves an offset: the source adds to the setting. A
            // centred (Alt) drag reaches either way from where the setting is.
            let overrides = previous.as_ref().is_some_and(|b| b.mode.is_replace());
            let now = current.and_then(|c| c.get_untracked());
            let span = (range.1 - range.0).abs();
            let ends = match (overrides, drag.centred) {
                (true, false) => crate::panels::mapping_mode::ends_after(
                    existing,
                    now,
                    range,
                    limits,
                    drag.amount,
                ),
                (true, true) => crate::panels::mapping_mode::centred_after(
                    existing,
                    now.unwrap_or(range.0),
                    span,
                    limits,
                    drag.amount,
                ),
                (false, false) => {
                    crate::panels::map_target::reach_after(existing, span, drag.amount)
                }
                (false, true) => crate::panels::mapping_mode::centred_after(
                    existing,
                    0.0,
                    span,
                    (f64::NEG_INFINITY, f64::INFINITY),
                    drag.amount,
                ),
            };
            if !drag.done {
                preview.set(Some(Shown {
                    ends,
                    overrides,
                    centred: drag.centred,
                }));
                return;
            }
            mode.drag.set(None);
            preview.set(None);
            // A drag that ends where it began on an unmapped setting maps nothing.
            if existing.is_none() && ends.0 == ends.1 {
                return;
            }
            if let Some(s) = session.0.get_value() {
                let input = crate::panels::map_control::with_ends(
                    crate::panels::map_control::picked(
                        armed.reader,
                        previous.as_ref().map(|b| &b.input),
                        range,
                    ),
                    ends.0,
                    ends.1,
                );
                let blend = previous
                    .as_ref()
                    .map_or(jstream_control::protocol::MappingMode::Add, |b| b.mode);
                let amount = previous.and_then(|b| b.amount);
                let edits = studio.collection.with_untracked(|c| {
                    c.as_ref().map_or_else(Vec::new, |c| {
                        map_target().set(c, input, amount, blend, None)
                    })
                });
                if !edits.is_empty() {
                    studio.apply(&s, edits);
                }
            }
        });
    }
    // How far the armed source moves this setting, while there is something to show.
    let shown = move || preview.get().or_else(armed_shown);
    let amount_text = move || {
        shown().map(|s| {
            scale.with_value(|scale| {
                crate::panels::mapping_mode::reach_label(s.ends, scale, s.centred)
            })
        })
    };
    // The band the amount covers along the setting's range, drawn on the button; none
    // for a setting with no range of its own.
    let band = move || {
        let s = shown()?;
        if matches!(
            scale.get_value(),
            crate::panels::mapping_mode::Scale::Unit(_)
        ) {
            return None;
        }
        let now = current.and_then(|c| c.get());
        crate::panels::mapping_mode::band(s.ends, s.overrides, now, range)
    };
    let band_at =
        move |end: fn((f64, f64)) -> f64| band().map(|b| format!("{:.2}%", end(b) * 100.0));
    // Binds what the Learn popover heard, over the setting's whole range: a learned
    // control takes the setting over, as a knob mapped in a DAW does.
    let learnt = move |reader: MotionKind| {
        menu.set(None);
        learning.set(false);
        if let Some(s) = session.0.get_value() {
            let amount = untrack(bound).and_then(|b| b.amount);
            let input = crate::panels::map_control::picked(reader, None, range);
            let edits = studio.collection.with_untracked(|c| {
                c.as_ref().map_or_else(Vec::new, |c| {
                    map_target().set(
                        c,
                        input,
                        amount,
                        jstream_control::protocol::MappingMode::Replace,
                        None,
                    )
                })
            });
            if !edits.is_empty() {
                studio.apply(&s, edits);
            }
        }
    };
    // The edits that make this setting follow a new channel named `name`, and its ID;
    // none, and the channel's ID, when it follows one already.
    let ensure = move |name: &str| -> (Vec<Edit>, String) {
        if let Some(id) = untrack(channel) {
            return (Vec::new(), id);
        }
        let scene = studio.selection.with_untracked(|sel| sel.scene.clone());
        let at = current
            .and_then(|c| c.get_untracked())
            .map_or(0.0, |v| fraction(v, range));
        let mut channel = studio.collection.with_untracked(|c| {
            // Named by the setting's path (`Logo.Opacity`), not the setting alone.
            let name = c.as_ref().map_or_else(
                || name.to_owned(),
                |c| {
                    studio.descriptors.with_untracked(|d| {
                        target.with_value(|t| {
                            crate::panels::channel_path::setting_path(c, d, t, name)
                        })
                    })
                },
            );
            crate::panels::channels::new_channel(
                &name,
                scene,
                at,
                c.as_ref().map_or(&[][..], |c| &c.channels[..]),
            )
        });
        // A control learned here moves over to the channel, over its whole range.
        if let Some(input) = untrack(bound).and_then(|b| carried(b.input)) {
            channel.inputs.push(input);
        }
        let binding = target.with_value(|t| follows(&channel.channel_id, t, range));
        let id = channel.channel_id.clone();
        (
            vec![
                Edit::ChannelSet { channel },
                Edit::BindingSetValue { binding },
            ],
            id,
        )
    };
    // The selected scene's family and its sequences, for Add to sequence.
    let sequences = move || {
        let scene = studio.selection.with(|s| s.scene.clone())?;
        studio.collection.with(|c| {
            let c = c.as_ref()?;
            let family = crate::panels::sequence::family(c, &scene);
            let list = c
                .scene(&family)
                .map(|s| s.timelines.clone())
                .unwrap_or_default();
            Some((family, list))
        })
    };
    // Adds this setting's channel (made if need be) as a lane of sequence `to`, or of a
    // new one, holding where the setting is now, and opens that sequence.
    let add_to = move |to: Option<TimelineId>| {
        menu.set(None);
        let Some(s) = session.0.get_value() else {
            return;
        };
        let Some((scene_id, list)) = untrack(sequences) else {
            studio.problem.set(Some(
                "Select a scene first: a sequence belongs to a scene.".into(),
            ));
            return;
        };
        let mut timeline = match to.and_then(|id| list.into_iter().find(|t| t.timeline_id == id)) {
            Some(t) => t,
            None => {
                let Some((id, name)) = studio
                    .collection
                    .with_untracked(|c| c.as_ref().map(crate::panels::sequence::fresh_sequence))
                else {
                    return;
                };
                crate::panels::sequence::empty_sequence(id, name)
            }
        };
        let (mut edits, id) = ensure(&label.get_value());
        let level = current
            .and_then(|c| c.get_untracked())
            .map_or(0.0, |v| fraction(v, range));
        // A sequence that already has the channel's lane needs no `timeline.set`, so no
        // empty undo step: it only opens.
        let added = crate::panels::sequence::with_lane(&mut timeline, &id, level);
        let timeline_id = timeline.timeline_id.clone();
        if added {
            edits.push(Edit::TimelineSet { scene_id, timeline });
        }
        if !edits.is_empty() {
            studio.apply(&s, edits);
        }
        crate::panels::sequence::open_sequence(studio, timeline_id);
    };
    // Removes every mapping onto the setting.
    let remove = move || {
        menu.set(None);
        let edits: Vec<Edit> = all()
            .into_iter()
            .map(|b| Edit::BindingClearValue {
                binding_id: b.binding_id,
            })
            .collect();
        if let (false, Some(s)) = (edits.is_empty(), session.0.get_value()) {
            studio.apply(&s, edits);
        }
    };
    // Bypasses every mapping onto the setting, or brings them all back when all are
    // bypassed.
    let bypassed = move || {
        let all = all();
        !all.is_empty() && all.iter().all(|b| !b.enabled)
    };
    let bypass = move || {
        menu.set(None);
        let enabled = bypassed();
        let edits: Vec<Edit> = all()
            .into_iter()
            .filter(|b| b.enabled != enabled)
            .map(|b| Edit::BindingSetValue {
                binding: ValueBinding { enabled, ..b },
            })
            .collect();
        if let (false, Some(s)) = (edits.is_empty(), session.0.get_value()) {
            studio.apply(&s, edits);
        }
    };
    let click = move |e: leptos::ev::MouseEvent| {
        if learning.get_untracked() {
            learning.set(false);
            return;
        }
        // A click from the keyboard (Enter or Space) has no pointer, so the menu opens
        // under the button.
        let (x, y) = match opener.get_untracked() {
            Some(button) if e.detail() == 0 => {
                let rect = crate::ui_scale::rect(&button);
                (rect.left() + rect.width() / 2.0, rect.bottom() - 12.0)
            }
            _ => crate::ui_scale::pointer(&e),
        };
        menu.set(Some(Menu::Open(x, y)));
    };
    let title = move || {
        match (learning.get(), bound()) {
        (true, _) => "Move a fader, knob or button on a MIDI controller, or a Mod in the DAW. Click to stop.".into(),
        (false, Some(binding)) => match channel() {
            Some(id) => format!(
                "Follows the channel “{}”. Click for its menu.",
                studio
                    .collection
                    .with(|c| c.as_ref().map_or(id.clone(), |c| c.channel_name(&id)))
            ),
            None => long_name(&binding).replace("Click to unbind it.", "Click for its menu."),
        },
        (false, None) => {
            "Map a control onto this setting: a MIDI control, a JTunnel Mod, a channel or a key. A right-click on the setting opens the same menu.".to_owned()
        }
    }
    };
    let text = move || match (learning.get(), bound()) {
        _ if amount_text().is_some() => amount_text().unwrap_or_default(),
        (true, _) => "Move…".to_owned(),
        (false, Some(binding)) => match channel() {
            Some(id) => studio
                .collection
                .with(|c| c.as_ref().map_or(id.clone(), |c| c.channel_name(&id))),
            None => short_name(&binding),
        },
        (false, None) => String::new(),
    };
    // Below the button, kept inside the window.
    let place = |x: f64, y: f64| {
        let (w, h) = match crate::ui_scale::window_size() {
            (0.0, _) | (_, 0.0) => (1600.0, 1000.0),
            size => size,
        };
        let left = (x - 200.0).min(w - 296.0).max(4.0);
        let top = if y + 330.0 > h {
            (y - 330.0).max(4.0)
        } else {
            y + 12.0
        };
        (format!("{left}px"), format!("{top}px"))
    };
    let open_menu = move || {
        let Menu::Open(x, y) = menu.get()? else {
            return None;
        };
        let name = label.get_value();
        let linked = channel();
        let more = all().len().saturating_sub(1);
        let mapped = bound().map(|b| {
            studio
                .collection
                .with(|c| crate::live_sources::reader_name(c.as_ref(), &b.input))
        });
        // A learned control (not a channel, which has its own Smooth) shows how long the
        // setting takes to follow it, which can be set here.
        let smoothing = (linked.is_none() && bound().as_ref().and_then(|b| smoothing_of(&b.input)).is_some()).then(|| {
            let value = Signal::derive(move || bound().and_then(|b| smoothing_of(&b.input)).map(f64::from));
            let send = move |v: f64| {
                if let (Some(mut binding), Some(s)) = (bound(), session.0.get_value()) {
                    set_smoothing(&mut binding.input, v.round().clamp(0.0, 10_000.0) as u32);
                    studio.apply(&s, vec![Edit::BindingSetValue { binding }]);
                    true
                } else {
                    false
                }
            };
            // The field's own arrow keys step it, rather than moving through the menu.
            let own_keys = |e: leptos::ev::KeyboardEvent| {
                if matches!(e.key().as_str(), "ArrowUp" | "ArrowDown" | "Home" | "End") {
                    e.stop_propagation();
                }
            };
            view! {
                <div class="control-menu-row" on:keydown=own_keys title="How long the setting takes to follow the control: longer is smoother, shorter is quicker">
                    <span>"Smoothing"</span>
                    <crate::panels::number::NumberField named=Signal::derive(|| "Smoothing".to_owned()) unit="ms" value=value step=10.0 decimals=0 min=0.0 max=10000.0 send=send />
                </div>
            }
        });
        let node = NodeRef::<leptos::html::Div>::new();
        crate::menu::focus_first(node);
        Some(view! {
            <div class="ctx-catcher" on:pointerdown=move |_| menu.set(None)></div>
            <div class="context-menu control-menu" role="menu" aria-label="Control" node_ref=node on:keydown=menu_keys
                style:left=place(x, y).0 style:top=place(x, y).1>
                <div class="ctx-head">{name}</div>
                <button type="button" class="menuitem" role="menuitem" on:click=move |_| map_control()>
                    <span class="ctx-check"></span>
                    <span class="ctx-label">"Map control…"</span>
                </button>
                <button type="button" class="menuitem" role="menuitem" on:click=move |_| { learning.set(true); menu.set(Some(Menu::Learn(x, y))); }>
                    <span class="ctx-check"></span>
                    <span class="ctx-label">"Learn"</span>
                    <span class="hint">"move a knob or a Mod"</span>
                </button>
                {mapped.map(|mapped| view! {
                    <div class="menu-sep"></div>
                    <div class="ctx-head">{match more {
                        0 => format!("Mapped to {mapped}"),
                        n => format!("Mapped to {mapped} and {n} more"),
                    }}</div>
                    {smoothing}
                    <button type="button" class="menuitem" role="menuitem" on:click=move |_| map_control()>
                        <span class="ctx-check"></span>
                        <span class="ctx-label">"Edit mapping…"</span>
                    </button>
                    {linked.clone().map(|id| view! {
                        <button type="button" class="menuitem" role="menuitem" on:click=move |_| { menu.set(None); crate::panels::channels::open_channel(studio, id.clone()); }>
                            <span class="ctx-check"></span>
                            <span class="ctx-label">"Open channel"</span>
                        </button>
                    })}
                    <button type="button" class="menuitem" role="menuitemcheckbox" aria-checked=bypassed().to_string() on:click=move |_| bypass()>
                        <span class="ctx-check">{bypassed().then_some("✓")}</span>
                        <span class="ctx-label">"Bypass"</span>
                        <span class="hint">"keep it, ignore it"</span>
                    </button>
                    <button type="button" class="menuitem danger" role="menuitem" on:click=move |_| remove()>
                        <span class="ctx-check"></span>
                        <span class="ctx-label">{if more > 0 { "Remove mappings" } else { "Remove mapping" }}</span>
                    </button>
                })}
                <div class="menu-sep"></div>
                {(clipboard.is_some() && current.is_some()).then(|| view! {
                    <button type="button" class="menuitem" role="menuitem" disabled=move || !can_copy() on:click=move |_| copy_value()>
                        <span class="ctx-check"></span>
                        <span class="ctx-label">"Copy value"</span>
                    </button>
                })}
                {set.is_some().then(|| view! {
                    <button type="button" class="menuitem" role="menuitem" disabled=move || !can_paste() on:click=move |_| paste_value()>
                        <span class="ctx-check"></span>
                        <span class="ctx-label">"Paste value"</span>
                        <span class="hint">{copied_text}</span>
                    </button>
                })}
                <button type="button" class="menuitem" role="menuitem" on:click=move |_| menu.set(Some(Menu::Sequence(x, y)))>
                    <span class="ctx-check"></span>
                    <span class="ctx-label">"Add to sequence"</span>
                    <span class="hint">"›"</span>
                </button>
            </div>
        })
    };
    let learn_menu = move || {
        let Menu::Learn(x, y) = menu.get()? else {
            return None;
        };
        let stop = move |_| {
            learning.set(false);
            menu.set(None);
        };
        Some(view! {
            <div class="ctx-catcher" on:pointerdown=stop></div>
            <div class="context-menu control-menu" role="dialog" aria-label="Learn" style:left=place(x, y).0 style:top=place(x, y).1
                on:keydown=move |e: leptos::ev::KeyboardEvent| {
                    if e.key() == "Escape" {
                        e.prevent_default();
                        e.stop_propagation();
                        learning.set(false);
                        close();
                    }
                }>
                <crate::panels::map_control::LearnPopover accept=learnt />
            </div>
        })
    };
    let sequence_menu = move || {
        let Menu::Sequence(x, y) = menu.get()? else {
            return None;
        };
        let mut list = sequences().map(|(_, l)| l).unwrap_or_default();
        // The open sequence first.
        if let Some(open) = studio.sequence.get()
            && let Some(n) = list.iter().position(|t| t.timeline_id == open)
        {
            let t = list.remove(n);
            list.insert(0, t);
        }
        let node = NodeRef::<leptos::html::Div>::new();
        crate::menu::focus_first(node);
        Some(view! {
            <div class="ctx-catcher" on:pointerdown=move |_| menu.set(None)></div>
            <div class="context-menu control-menu" role="menu" aria-label="Add to sequence" node_ref=node on:keydown=menu_keys
                style:left=place(x, y).0 style:top=place(x, y).1>
                <div class="ctx-head">"Add a lane to"</div>
                {list.into_iter().map(|t| {
                    let name = crate::panels::sequence::timeline_name(&t);
                    let id = t.timeline_id.clone();
                    view! {
                        <button type="button" class="menuitem" role="menuitem" on:click=move |_| add_to(Some(id.clone()))>
                            <span class="ctx-check"></span>
                            <span class="ctx-label">{name}</span>
                        </button>
                    }
                }).collect_view()}
                <div class="menu-sep"></div>
                <button type="button" class="menuitem" role="menuitem" on:click=move |_| add_to(None)>
                    <span class="ctx-check"></span>
                    <span class="ctx-label">"New sequence"</span>
                </button>
            </div>
        })
    };
    view! {
        <button
            type="button"
            class="learn"
            node_ref=opener
            class:learning=learning
            class:bound=move || bound().is_some()
            class:bypassed=bypassed
            class:amount=move || amount_text().is_some()
            class:banded=move || band().is_some()
            style:--band-lo=move || band_at(|b| b.0)
            style:--band-hi=move || band_at(|b| b.1)
            class:chip=move || channel().is_some()
            data-learn=own_id
            title=title
            aria-label=title
            aria-haspopup="menu"
            on:click=click
        >
            {move || channel().is_none().then(|| view! { <Icon name="midi" size=13 /> })}
            {text}
        </button>
        {open_menu}
        {learn_menu}
        {sequence_menu}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_control::protocol::{BusId, SourceId};

    #[test]
    fn a_pasted_value_stays_in_range_and_a_switch_takes_off_or_on() {
        assert_eq!(pasted(-12.0, FADER_THROW, false), -12.0);
        assert_eq!(pasted(20.0, FADER_THROW, false), 6.0);
        assert_eq!(pasted(0.7, SWITCH, true), 1.0);
        assert_eq!(pasted(-3.0, SWITCH, true), 0.0);
    }

    fn control(input: &str, controller: u8, count: u64) -> MidiControlInfo {
        MidiControlInfo {
            input: input.into(),
            channel: 1,
            controller,
            value: 64,
            count,
        }
    }

    #[test]
    fn learn_takes_the_input_whose_note_count_grew() {
        let note = |input: &str, n: u8, count: u64| MidiNoteInfo {
            input: input.into(),
            channel: 10,
            note: n,
            velocity: 100,
            count,
        };
        let before = [note("Pads", 36, 4), note("Keys", 60, 9)];
        assert_eq!(note_played(&before, &before), None);
        let now = [note("Pads", 38, 6), note("Keys", 60, 9)];
        assert_eq!(note_played(&before, &now), Some(note("Pads", 38, 6)));
        assert_eq!(
            note_played(&before, &[note("Drums", 40, 1)]),
            Some(note("Drums", 40, 1)),
            "a new input counts"
        );
    }

    #[test]
    fn a_right_click_in_free_text_keeps_the_browsers_menu() {
        assert!(keeps_own_menu("TEXTAREA", ""));
        assert!(keeps_own_menu("INPUT", "text"));
        assert!(keeps_own_menu("input", ""));
        assert!(!keeps_own_menu("INPUT", "number"));
        assert!(!keeps_own_menu("INPUT", "range"));
        assert!(!keeps_own_menu("INPUT", "checkbox"));
        assert!(!keeps_own_menu("LABEL", ""));
    }

    #[test]
    fn the_moved_control_is_the_first_whose_count_grew() {
        let baseline = [control("Bitwig", 7, 3), control("Pads", 1, 9)];
        assert_eq!(moved(&baseline, &baseline), None);
        let now = [control("Bitwig", 7, 3), control("Pads", 21, 10)];
        assert_eq!(moved(&baseline, &now).map(|c| c.controller), Some(21));
        let new_input = [control("Bitwig", 7, 3), control("Knobs", 74, 1)];
        assert_eq!(
            moved(&baseline, &new_input).map(|c| c.input),
            Some("Knobs".into())
        );
    }

    #[test]
    fn a_learned_binding_reads_that_control_over_the_range() {
        let target = ValueTarget::BusGain {
            bus_id: BusId::master(),
        };
        let binding = learned(&control("Bitwig", 7, 1), &target, FADER_THROW);
        assert_eq!(binding.problem(), None);
        assert_eq!(binding.binding_id, learn_id(&target));
        assert_eq!(short_name(&binding), "CC 7");
        assert!(long_name(&binding).contains("channel 1 from Bitwig"));
        let other = ValueTarget::SourceGain {
            source_id: SourceId::new("mic"),
        };
        assert_ne!(learn_id(&other), learn_id(&target));
    }

    #[test]
    fn following_a_channel_maps_it_onto_the_range_from_where_the_setting_is() {
        let target = ValueTarget::SourceGain {
            source_id: SourceId::new("mic"),
        };
        let binding = follows("key_light", &target, (0.0, 2.5));
        assert_eq!(binding.problem(), None);
        assert_eq!(binding.binding_id, learn_id(&target));
        assert!(
            matches!(binding.input, MotionKind::Channel { ref channel_id, .. } if channel_id == "key_light")
        );
        assert_eq!(fraction(1.25, (0.0, 2.5)), 0.5);
        assert_eq!(fraction(9.0, (0.0, 2.5)), 1.0);
        assert_eq!(fraction(1.0, (1.0, 1.0)), 0.0);
    }

    #[test]
    fn only_a_live_number_with_ends_or_a_switch_takes_a_controller() {
        let param = |ty: ParamType, live: bool| ParamDescriptor {
            warning: None,
            id: "p".into(),
            ty,
            default: serde_json::Value::Null,
            label: "P".into(),
            description: None,
            group: None,
            advanced: false,
            visible_if: None,
            live,
        };
        let float = ParamType::Float {
            min: Some(0.0),
            max: Some(2.0),
            step: None,
            unit: None,
        };
        assert_eq!(param_range(&param(float.clone(), true)), Some((0.0, 2.0)));
        assert_eq!(param_range(&param(float, false)), None);
        assert_eq!(param_range(&param(ParamType::Bool, true)), Some((0.0, 1.0)));
        let list = |n: usize| ParamType::Enum {
            options: (0..n)
                .map(|i| jstream_control::protocol::EnumOption {
                    value: format!("o{i}"),
                    label: format!("Option {i}"),
                })
                .collect(),
        };
        assert_eq!(param_range(&param(list(3), true)), Some((0.0, 2.0)));
        assert_eq!(param_range(&param(list(3), false)), None);
        assert_eq!(param_range(&param(list(0), true)), None);
        let open = ParamType::Int {
            min: Some(0),
            max: None,
            step: None,
            unit: None,
        };
        assert_eq!(param_range(&param(open.clone(), true)), None);
        // It takes one through a nominal range, telling amounts in its unit.
        assert_eq!(
            param_reach(&param(open, true)),
            Some((
                (0.0, 100.0),
                Some(OpenRange {
                    limits: (0.0, OPEN_LIMIT),
                    unit: String::new(),
                })
            ))
        );
        let gain = ParamType::Float {
            min: None,
            max: None,
            step: Some(0.1),
            unit: Some("dB".into()),
        };
        let mut around = param(gain, true);
        around.default = serde_json::json!(-6.0);
        let (range, open) = param_reach(&around).expect("a live number takes a controller");
        assert!((range.0 + 11.0).abs() < 1e-9 && (range.1 + 1.0).abs() < 1e-9);
        assert_eq!(open.map(|o| o.unit), Some("dB".into()));
        assert_eq!(
            param_reach(&param(ParamType::Bool, true)),
            Some(((0.0, 1.0), None))
        );
    }

    /// Make channel carries a learned CC over to the new channel, over 0 to 1.
    #[test]
    fn a_learned_control_moves_to_the_channel_over_its_whole_range() {
        let learned = MotionKind::Midi {
            control: MotionMidiControl::Cc,
            controller: Some(7),
            channel: Some(1),
            input: Some("Pad".into()),
            smoothing_ms: 50,
            curve: MotionCurve::Linear,
            from: Finite32::new(-60.0).unwrap_or(Finite32::ZERO),
            to: Finite32::new(6.0).unwrap_or(Finite32::ZERO),
        };
        let Some(MotionKind::Midi {
            controller,
            from,
            to,
            ..
        }) = carried(learned)
        else {
            panic!("a MIDI control is carried");
        };
        assert_eq!(controller, Some(7));
        assert_eq!((from, to), (Finite32::ZERO, Finite32::ONE));
        assert_eq!(
            carried(MotionKind::Channel {
                channel_id: "c".into(),
                smoothing_ms: 0,
                curve: MotionCurve::Linear,
                from: Finite32::ZERO,
                to: Finite32::ONE,
            }),
            None
        );
    }
}
