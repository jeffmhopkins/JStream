//! The header bar along the top of the shell: the brand,
//! the File, Edit, View, Layout and Help menus (Help's links and About dialog are in
//! `about.rs`; Check for updates is in `updates.rs`, on in the desktop app only, and File ›
//! Settings…, Video settings… and Plugins… open the Settings dialog in `settings.rs`), the stats readout (frame rate, dropped frames,
//! CPU and GPU), Studio mode,
//! Record, and Go Live / End stream. The View and Layout menus change the workspace's
//! dock (`workspace.rs`), and the View menu opens the program and multiview projectors
//! (`projector.rs`). It keeps its own copy of the outputs, like the outputs panel does, and reports
//! a failed call in the shell's problem bar.

use crate::about::{self, About, Link};
use crate::app::{SessionContext, SessionInfo};
use crate::canvas::model::{history, is_history_empty};
use crate::dialog::Modal;
use crate::dock::PanelId;
use crate::menu::{move_focus, step};
use crate::panels::outputs::{
    OutputRow, Vcam, go_live_targets, is_running, live_outputs, load, start_blocker,
    start_or_stop_all, vcam_feeding,
};
use crate::project::{
    AfterSave, OpenProject, ProjectAsk, ProjectDialog, RecoveredDialog, UnsavedDialog, is_save_key,
    open_now, project_name, save_now,
};
use crate::projector::{self, Request, Target};
use crate::settings::{SettingsDialog, SettingsPage};
use crate::store::Studio;
use crate::updates::UpdateDialog;
use crate::workspace::DockState;
use futures_util::StreamExt;
use jstream_control::protocol::{
    Action, DropCounts, EngineLoad, Event, HistoryOp, OutputId, OutputKind, OutputState,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos::wasm_bindgen::JsCast;

/// The recording outputs Record starts: every recording that is stopped or failed.
pub fn record_targets<'a>(rows: impl IntoIterator<Item = &'a OutputRow>) -> Vec<OutputId> {
    rows.into_iter()
        .filter(|row| matches!(row.info.kind, OutputKind::Record { .. }))
        .filter(|row| start_blocker(row, Vcam::Unknown).is_none())
        .map(|row| row.info.output_id.clone())
        .collect()
}

/// The recording outputs that run: what "Stop recording" stops.
pub fn recording<'a>(rows: impl IntoIterator<Item = &'a OutputRow>) -> Vec<OutputId> {
    rows.into_iter()
        .filter(|row| matches!(row.info.kind, OutputKind::Record { .. }))
        .filter(|row| is_running(row.state))
        .map(|row| row.info.output_id.clone())
        .collect()
}

/// What the Record button does when pressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordButton {
    /// No recording output exists: the button is disabled.
    NoRecording,
    /// Recordings run: pressing stops them.
    Stop(Vec<OutputId>),
    /// None runs: pressing starts these.
    Start(Vec<OutputId>),
}

impl RecordButton {
    /// The button for these outputs.
    pub fn of(rows: &[OutputRow]) -> RecordButton {
        let running = recording(rows);
        if !running.is_empty() {
            return RecordButton::Stop(running);
        }
        let targets = record_targets(rows);
        if targets.is_empty() {
            RecordButton::NoRecording
        } else {
            RecordButton::Start(targets)
        }
    }
}

/// Video frames the outputs lost while they ran, from `stats.tick`'s running totals
/// (#1690). Only an output's, a recording's or the virtual camera's losses matter to a
/// show (#1698): while none runs
/// the pipeline only feeds this machine's previews, and what it drops then is counted
/// nowhere here, so the readout never suggests a stream is in trouble when there is
/// none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dropped {
    /// The last tick's `seq` and totals.
    last: Option<(u64, DropCounts)>,
    /// Whether an output ran at the last tick.
    running: bool,
    /// The frames dropped since outputs last began running.
    count: u64,
}

impl Dropped {
    /// Takes one `stats.tick`, and whether it lists a running output. The drops since
    /// the last tick count when an output ran at its start, so the interval an output
    /// started in doesn't and the one it stopped in does; the count starts over when
    /// outputs begin to run after none did. A `seq` that doesn't
    /// increase, or a total that shrank, means the engine restarted: nothing is counted
    /// for that tick.
    pub fn observe(&mut self, seq: u64, drops: DropCounts, running: bool) {
        if running && !self.running {
            self.count = 0;
        }
        if let Some((last_seq, last)) = self.last
            && seq > last_seq
            && !shrank(drops, last)
            && self.running
        {
            self.count = self
                .count
                .saturating_add(frames(drops).saturating_sub(frames(last)));
        }
        self.last = Some((seq, drops));
        self.running = running;
    }

    /// Video frames dropped since outputs began running, while one runs, or `None`.
    pub fn frames(&self) -> Option<u64> {
        self.running.then_some(self.count)
    }
}

/// The program's frame rate and the engine's CPU use over the last `stats.tick`
/// interval, from the two ticks' loads (protocol 0.48), and its GPU use, which the
/// engine reads over that interval itself (protocol 0.216).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Load {
    /// The last tick's `seq` and load.
    last: Option<(u64, EngineLoad)>,
    /// Frames a second the program drew, rounded, or `None` while it drew none.
    fps: Option<u64>,
    /// The share of every logical CPU the engine's process used, in tenths of a
    /// percent, or `None` when the engine doesn't read it.
    cpu: Option<u64>,
    /// The share of its busiest GPU engine the engine's process kept busy, in tenths of
    /// a percent, or `None` when the engine doesn't read it.
    gpu: Option<u64>,
}

impl Load {
    /// Takes one `stats.tick`'s load. A tick without one (an engine before 0.48)
    /// clears the readout. A `seq` that doesn't increase, or a clock or total that went
    /// back, means the engine restarted: the next tick gives the next rates.
    pub fn observe(&mut self, seq: u64, load: Option<EngineLoad>) {
        let Some(now) = load else {
            *self = Self::default();
            return;
        };
        (self.fps, self.cpu) = match self.last {
            Some((last_seq, before))
                if seq > last_seq
                    && now.elapsed_ms > before.elapsed_ms
                    && now.program_frames >= before.program_frames =>
            {
                rates(before, now)
            }
            _ => (None, None),
        };
        // Already a share over the last interval: it needs no earlier tick.
        self.gpu = now
            .gpu_permille
            .map(|permille| u64::from(permille.min(1_000)));
        self.last = Some((seq, now));
    }

    /// "60 fps", while the program draws.
    pub fn fps(&self) -> Option<String> {
        self.fps.map(|fps| format!("{fps} fps"))
    }

    /// "CPU 3%", or "CPU <1%" for a share below half a percent, none at all included:
    /// Windows counts CPU time in clock ticks, so an idle second can read as 0 ms.
    pub fn cpu(&self) -> Option<String> {
        self.cpu.map(|tenths| match tenths {
            0..=4 => "CPU <1%".to_owned(),
            _ => format!("CPU {}%", rounded(tenths, 10)),
        })
    }

    /// "GPU 41%", or "GPU <1%" for a share below half a percent, an idle GPU
    /// included, like the CPU's.
    pub fn gpu(&self) -> Option<String> {
        self.gpu.map(|tenths| match tenths {
            0..=4 => "GPU <1%".to_owned(),
            _ => format!("GPU {}%", rounded(tenths, 10)),
        })
    }
}

/// The frame rate and CPU share between two loads, `before` strictly earlier, in
/// whole frames a second and tenths of a percent.
fn rates(before: EngineLoad, now: EngineLoad) -> (Option<u64>, Option<u64>) {
    let ms = now.elapsed_ms - before.elapsed_ms;
    let frames = now.program_frames - before.program_frames;
    let fps = (frames > 0).then(|| rounded(frames.saturating_mul(1_000), ms));
    let cpu = match (before.cpu_ms, now.cpu_ms) {
        (Some(before_ms), Some(now_ms)) if now_ms >= before_ms && now.cpus > 0 => Some(rounded(
            (now_ms - before_ms).saturating_mul(1_000),
            ms.saturating_mul(u64::from(now.cpus)),
        )),
        _ => None,
    };
    (fps, cpu)
}

/// `n / d` rounded to the nearest whole number, `d` above zero.
fn rounded(n: u64, d: u64) -> u64 {
    n.saturating_add(d / 2) / d
}

/// The video frames among `drops`: captured, rendered and encoded frames.
fn frames(drops: DropCounts) -> u64 {
    drops
        .capture_frames
        .saturating_add(drops.render_ticks)
        .saturating_add(drops.encode_frames)
}

/// Whether any total in `now` is below `before`'s.
fn shrank(now: DropCounts, before: DropCounts) -> bool {
    now.capture_frames < before.capture_frames
        || now.audio_frames < before.audio_frames
        || now.render_ticks < before.render_ticks
        || now.encode_frames < before.encode_frames
        || now.encode_blocks < before.encode_blocks
        || now.output_packets < before.output_packets
}

/// Where the browser keeps whether studio mode is on.
const STUDIO_MODE_KEY: &str = "jstream.studio-mode";

/// Whether the browser kept studio mode on. Storage can be off; it is then off.
pub(crate) fn kept_studio_mode() -> bool {
    window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|storage| storage.get_item(STUDIO_MODE_KEY).ok().flatten())
        .is_some_and(|value| value == "on")
}

/// Calls `changed` with studio mode each time another window of this browser (the
/// workspace, seen from a projector) keeps a new value, until the calling component is
/// cleaned up.
pub(crate) fn on_kept_studio_mode(changed: impl Fn(bool) + 'static) {
    let listener = window_event_listener(leptos::ev::storage, move |event| {
        if event.key().as_deref() == Some(STUDIO_MODE_KEY) {
            changed(event.new_value().as_deref() == Some("on"));
        }
    });
    on_cleanup(move || listener.remove());
}

/// Keeps studio mode in the browser's storage, when it has storage.
fn keep_studio_mode(on: bool) {
    if let Ok(Some(storage)) = window().local_storage() {
        let _ = storage.set_item(STUDIO_MODE_KEY, if on { "on" } else { "off" });
    }
}

/// A top menu of the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Menu {
    File,
    Edit,
    View,
    Layout,
    Help,
}

impl Menu {
    /// The menus along the bar, left to right: View and Layout only with a dock.
    fn bar(dock: bool) -> &'static [Menu] {
        if dock {
            &[Menu::File, Menu::Edit, Menu::View, Menu::Layout, Menu::Help]
        } else {
            &[Menu::File, Menu::Edit, Menu::Help]
        }
    }

    /// The menu `delta` places along `bar` from this one, wrapping at both ends.
    fn beside(self, bar: &[Menu], delta: isize) -> Menu {
        let at = bar.iter().position(|menu| *menu == self);
        step(bar.len(), at, delta)
            .and_then(|n| bar.get(n).copied())
            .unwrap_or(self)
    }

    /// Its name in the page, which finds its button and dropdown.
    fn key(self) -> &'static str {
        match self {
            Menu::File => "file",
            Menu::Edit => "edit",
            Menu::View => "view",
            Menu::Layout => "layout",
            Menu::Help => "help",
        }
    }
}

/// The element of `menu` that `part` selects, such as its button or its dropdown.
fn menu_part(menu: Menu, part: &str) -> Option<leptos::web_sys::HtmlElement> {
    let selector = format!(
        ".app-header .top-menu[data-menu=\"{}\"] > {part}",
        menu.key()
    );
    document()
        .query_selector(&selector)
        .ok()
        .flatten()?
        .dyn_into()
        .ok()
}

/// Focuses the first (`true`) or last enabled item of `menu`'s dropdown, once it is drawn.
fn focus_item(menu: Menu, first: bool) {
    request_animation_frame(move || {
        if let Some(dropdown) = menu_part(menu, ".dropdown") {
            move_focus(&dropdown, 0, Some(first));
        }
    });
}

/// Focuses `menu`'s button.
fn focus_button(menu: Menu) {
    if let Some(button) = menu_part(menu, ".menu-button") {
        let _ = button.focus();
    }
}

/// View › UI scale: the page's scale between a smaller and a larger step, Chrome's zoom
/// row, with the keys that do the same in each button's tooltip. The value resets to
/// 100 %. Clicks leave the menu open, so the scale can be stepped while watching it.
fn scale_row() -> impl IntoView {
    use crate::ui_scale::{self, UiScale};
    let Some(UiScale(scale)) = use_context::<UiScale>() else {
        return ().into_any();
    };
    let command = if crate::host::on_macos() {
        "⌘"
    } else {
        "Ctrl+"
    };
    let set = move |next: u16| scale.set(next);
    view! {
        <div class="menu-scale" role="group" aria-label="UI scale">
            <span class="menu-scale-label">"UI scale"</span>
            <button
                class="menuitem scale-step"
                role="menuitem"
                aria-label="Smaller"
                title=format!("Smaller ({command}-)")
                disabled=move || scale.get() == ui_scale::STEPS[0]
                on:click=move |_| set(ui_scale::step(scale.get_untracked(), false))
            >
                "−"
            </button>
            <button
                class="menuitem scale-value"
                role="menuitem"
                aria-label=move || format!("UI scale {}: back to 100%", ui_scale::label(scale.get()))
                title=format!("Back to 100% ({command}0)")
                on:click=move |_| set(ui_scale::DEFAULT)
            >
                {move || ui_scale::label(scale.get())}
            </button>
            <button
                class="menuitem scale-step"
                role="menuitem"
                aria-label="Larger"
                title=format!("Larger ({command}=)")
                disabled=move || scale.get() == ui_scale::STEPS[ui_scale::STEPS.len() - 1]
                on:click=move |_| set(ui_scale::step(scale.get_untracked(), true))
            >
                "+"
            </button>
        </div>
    }
    .into_any()
}

/// File › Connection details…: the engine the session is connected to, the protocol it
/// speaks, the client ID this window acts as, and the last revision it heard of.
#[component]
fn ConnectionDialog(
    /// The open session's details.
    info: RwSignal<SessionInfo>,
    /// Closes the dialog.
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <Modal label="Connection details" class="connection-dialog" cancel=close>
            <div class="modal-header">
                <div class="modal-titles">
                    <h2 class="modal-title">"Connection details"</h2>
                </div>
                <button type="button" class="modal-close" aria-label="Close" on:click=move |_| close()>"×"</button>
            </div>
            <dl class="connection">
                <dt>"Engine"</dt>
                <dd>{move || info.with(|i| i.url.clone())}</dd>
                <dt>"Protocol"</dt>
                <dd>{move || info.with(|i| i.protocol.clone())}</dd>
                <dt>"Client"</dt>
                <dd>{move || info.with(|i| i.client_id.clone())}</dd>
                <dt>"Revision"</dt>
                <dd>{move || info.with(|i| i.rev.clone())}</dd>
            </dl>
            <div class="modal-footer">
                <button type="button" class="secondary" data-primary on:click=move |_| close()>
                    "Close"
                </button>
            </div>
        </Modal>
    }
}

/// The header bar.
#[component]
pub fn Header(
    /// The open session's details, which the File menu shows.
    info: RwSignal<SessionInfo>,
    /// Ends the session.
    disconnect: impl Fn() + 'static,
) -> impl IntoView {
    let session = expect_context::<SessionContext>();
    let studio = expect_context::<Studio>();
    let rows = RwSignal::new(Vec::<OutputRow>::new());
    let dropped = RwSignal::new(Dropped::default());
    let engine_load = RwSignal::new(Load::default());
    let open = RwSignal::new(None::<Menu>);
    let about_open = RwSignal::new(false);
    let settings = use_context::<SettingsDialog>();
    let connection_open = RwSignal::new(false);
    let update_open = RwSignal::new(false);
    let in_desktop = crate::host::desktop().is_some();
    // The project dialog, with the path its field starts with, the folder Browse… opens
    // in, and whether it drops the open project's unsaved changes.
    let project_ask = RwSignal::new(None::<(ProjectAsk, String, String, bool)>);
    // "Save changes?", with what waits on the answer.
    let unsaved_ask = RwSignal::new(None::<AfterSave>);
    // "Unsaved changes restored", said once per page for a recovered project.
    let recovered_open = RwSignal::new(false);
    let recovered_told = StoredValue::new(false);
    let project = use_context::<OpenProject>().unwrap_or_default().0;
    let protocol = Signal::derive(move || info.with(|i| i.protocol.clone()));
    let loads = StoredValue::new(0_u64);
    let disconnect = StoredValue::new_local(disconnect);
    let dock = use_context::<DockState>().map(|d| d.0);
    studio.studio_mode.set(kept_studio_mode());

    let reload = move || {
        let Some(session) = session.get() else {
            return;
        };
        let Some(mine) = loads.try_update_value(|n| {
            *n += 1;
            *n
        }) else {
            return;
        };
        spawn_local(async move {
            let loaded = load(&*session.control).await;
            if loads.try_get_value() != Some(mine) {
                return;
            }
            match loaded {
                Ok(snapshot) => {
                    rows.try_set(snapshot.outputs);
                }
                Err(problem) => {
                    studio.problem.try_set(Some(problem));
                }
            }
        });
    };

    // The open project and the recent ones: read at start and after every
    // switch, whichever client or agent made it.
    let reload_project = move || {
        let Some(session) = session.get() else {
            return;
        };
        spawn_local(async move {
            let found = crate::project::info(&*session.control).await;
            project.try_set(found);
        });
    };

    // A stream key changed, which no event reports: re-read whether Go Live can start.
    Effect::new(move |previous: Option<u64>| {
        let now = studio.keys_changed.get();
        if previous.is_some() {
            reload();
        }
        now
    });

    if let Some(current) = session.get() {
        let mut events = current.control.events();
        drop(current);
        reload();
        reload_project();
        spawn_local(async move {
            while let Some(event) = events.next().await {
                match event {
                    Event::StateChanged { .. } => reload(),
                    Event::EventsDropped { .. } => {
                        reload();
                        reload_project();
                    }
                    Event::CollectionFileChanged { .. }
                    | Event::CollectionUnsavedChanged { .. } => {
                        reload_project();
                    }
                    Event::OutputStateChanged {
                        output_id, state, ..
                    } => {
                        let known = rows.try_update(|rows| {
                            rows.iter_mut()
                                .find(|row| row.info.output_id == output_id)
                                .map(|row| row.state = state)
                                .is_some()
                        });
                        if known == Some(false) {
                            reload();
                        }
                    }
                    Event::StatsTick {
                        seq,
                        drops,
                        load: now,
                        outputs,
                        ..
                    } => {
                        let running = !outputs.is_empty()
                            || rows
                                .try_with_untracked(|rows| vcam_feeding(rows))
                                .unwrap_or(false);
                        dropped.try_update(|d| d.observe(seq, drops, running));
                        engine_load.try_update(|l| l.observe(seq, now));
                    }
                    _ => {}
                }
            }
        });
    }

    // Starts or stops `outputs`, reporting every failure in the problem bar.
    let start_or_stop = move |outputs: Vec<OutputId>, start: bool| {
        let Some(session) = session.get() else {
            return;
        };
        spawn_local(async move {
            let outcome = start_or_stop_all(&*session.control, outputs, start).await;
            if let Err(problem) = outcome {
                studio.problem.try_set(Some(problem));
            }
        });
    };
    let undo_or_redo = move |op: HistoryOp| {
        open.set(None);
        let Some(session) = session.get() else {
            return;
        };
        spawn_local(async move {
            if let Err(error) = history(&*session.control, op).await {
                let problem = if is_history_empty(&error) {
                    match op {
                        HistoryOp::Redo => "Nothing to redo.".to_owned(),
                        _ => "Nothing to undo.".to_owned(),
                    }
                } else {
                    error.to_string()
                };
                studio.problem.try_set(Some(problem));
            }
        });
    };

    let running = move || {
        rows.with(|rows| {
            rows.iter()
                .filter(|row| !matches!(row.state, OutputState::Stopped | OutputState::Failed))
                .count()
        })
    };
    let unsaved = move || project.with_untracked(|p| p.as_ref().is_some_and(|p| p.unsaved));
    let open_name = move || {
        project.with_untracked(|p| {
            p.as_ref()
                .map(|p| project_name(&p.path))
                .unwrap_or_default()
        })
    };
    // What a step does once unsaved changes are saved or dropped (`discard`).
    let proceed = move |after: AfterSave, discard: bool| match after {
        AfterSave::Ask(ask) => {
            let (start, folder) = project.with_untracked(|p| {
                let open = p.as_ref().map(|p| p.path.as_str());
                (ask.suggested(open), ProjectAsk::browse_folder(open))
            });
            project_ask.set(Some((ask, start, folder, discard)));
        }
        AfterSave::Recent(path) => {
            if running() > 0 {
                project_ask.set(Some((ProjectAsk::Open, path, String::new(), discard)));
            } else {
                open_now(session.get(), studio, path, discard);
            }
        }
        AfterSave::Quit => crate::host::answer_close(if discard {
            crate::host::CloseAnswer::Discard
        } else {
            crate::host::CloseAnswer::Close
        }),
    };
    // A step that replaces the open project asks about unsaved changes first.
    let guarded = move |after: AfterSave| {
        if unsaved() {
            unsaved_ask.set(Some(after));
        } else {
            proceed(after, false);
        }
    };
    let ask_project = move |ask: ProjectAsk| {
        open.set(None);
        if ask.switches() {
            guarded(AfterSave::Ask(ask));
        } else {
            proceed(AfterSave::Ask(ask), false);
        }
    };
    let open_recent = move |path: String| {
        open.set(None);
        guarded(AfterSave::Recent(path));
    };
    let save_project = move || {
        open.set(None);
        if project.with_untracked(Option::is_some) {
            save_now(session.get(), studio, open_name());
        }
    };
    // File › Save project's key. A chord the person bound to something else keeps it.
    let save_key = window_event_listener(leptos::ev::keydown, move |event| {
        if event.default_prevented()
            || event.repeat()
            || !is_save_key(
                &event.key(),
                event.ctrl_key(),
                event.meta_key(),
                event.alt_key(),
                event.shift_key(),
            )
        {
            return;
        }
        let bound = crate::hotkeys::of_event(&event).is_some_and(|chord| {
            studio.collection.with_untracked(|c| {
                c.as_ref()
                    .is_some_and(|c| !c.hotkey_actions(&chord).is_empty())
            })
        });
        if bound || project.with_untracked(Option::is_none) {
            return;
        }
        // The browser's own Save page… never opens over the app.
        event.prevent_default();
        save_project();
    });
    on_cleanup(move || save_key.remove());
    // The desktop app asks before it closes with unsaved changes.
    let closing = crate::host::on_close_requested(move || {
        if unsaved() {
            unsaved_ask.set(Some(AfterSave::Quit));
        } else {
            crate::host::answer_close(crate::host::CloseAnswer::Close);
        }
    });
    on_cleanup(move || {
        if let Some(closing) = closing {
            closing.remove();
        }
    });
    // A project restored with unsaved changes says so, once.
    Effect::new(move |_| {
        let recovered = project.with(|p| p.as_ref().is_some_and(|p| p.recovered));
        if recovered && !recovered_told.get_value() {
            recovered_told.set_value(true);
            recovered_open.set(true);
        }
    });
    let targets = move || rows.with(|rows| go_live_targets(rows.iter()));
    let live = move || rows.with(|rows| live_outputs(rows.iter()));
    let record = move || rows.with(|rows| RecordButton::of(rows));
    // Escape closes an open menu wherever focus is: WebKit doesn't focus a clicked button,
    // so the key may not reach the header.
    let escape = window_event_listener(leptos::ev::keydown, move |event| {
        if event.key() == "Escape" && open.get_untracked().is_some() {
            open.set(None);
        }
    });
    on_cleanup(move || escape.remove());
    // The bar behaves like a desktop menu bar: a click opens or closes a menu; while one is
    // open, pointing at another opens that one instead; the arrow keys move along the bar
    // and through the open menu.
    let bar = Menu::bar(dock.is_some());
    let toggle =
        move |menu: Menu| open.update(|open| *open = (*open != Some(menu)).then_some(menu));
    // Focus moves to the menu's button at once and to its item once the dropdown is drawn:
    // the dropdown that held focus goes now, and a key pressed before the next frame must
    // still reach the bar rather than the page.
    let open_at = move |menu: Menu, first: bool| {
        open.set(Some(menu));
        focus_button(menu);
        focus_item(menu, first);
    };
    // A key with Ctrl, Alt or Meta is left to the hotkeys: only plain keys drive the bar.
    let modified =
        |event: &leptos::ev::KeyboardEvent| event.ctrl_key() || event.alt_key() || event.meta_key();
    let button_keys = move |menu: Menu| {
        move |event: leptos::ev::KeyboardEvent| match event.key().as_str() {
            _ if modified(&event) => {}
            "ArrowDown" | "Enter" | " " => {
                event.prevent_default();
                open_at(menu, true);
            }
            "ArrowUp" => {
                event.prevent_default();
                open_at(menu, false);
            }
            key @ ("ArrowLeft" | "ArrowRight") => {
                event.prevent_default();
                let next = menu.beside(bar, if key == "ArrowLeft" { -1 } else { 1 });
                if open.get_untracked().is_some() {
                    open_at(next, true);
                } else {
                    focus_button(next);
                }
            }
            _ => {}
        }
    };
    let dropdown_keys = move |menu: Menu| {
        move |event: leptos::ev::KeyboardEvent| {
            if modified(&event) {
                return;
            }
            let (delta, to) = match event.key().as_str() {
                "ArrowDown" => (1, None),
                "ArrowUp" => (-1, None),
                "Home" => (0, Some(true)),
                "End" => (0, Some(false)),
                key @ ("ArrowLeft" | "ArrowRight") => {
                    event.prevent_default();
                    open_at(
                        menu.beside(bar, if key == "ArrowLeft" { -1 } else { 1 }),
                        true,
                    );
                    return;
                }
                "Escape" => {
                    event.prevent_default();
                    event.stop_propagation();
                    open.set(None);
                    focus_button(menu);
                    return;
                }
                "Tab" => {
                    open.set(None);
                    return;
                }
                _ => return,
            };
            event.prevent_default();
            if let Some(dropdown) = event
                .current_target()
                .and_then(|target| target.dyn_into::<leptos::web_sys::Element>().ok())
            {
                move_focus(&dropdown, delta, to);
            }
        }
    };
    let menu_button = move |menu: Menu, label: AnyView| {
        view! {
            <button
                class="menu-button"
                class:open=move || open.get() == Some(menu)
                aria-haspopup="menu"
                aria-expanded=move || if open.get() == Some(menu) { "true" } else { "false" }
                on:click=move |_| toggle(menu)
                on:pointerenter=move |_| {
                    if open.get_untracked().is_some_and(|other| other != menu) {
                        open.set(Some(menu));
                        focus_button(menu);
                    }
                }
                on:keydown=button_keys(menu)
            >
                {label}
            </button>
        }
    };

    view! {
        <header
            class="app-header"
            data-rev=move || info.with(|i| i.rev.clone())
        >
            <span class="brand"><img class="brand-mark" src=about::ICON alt="" width="22" height="22" />"JStream"</span>
            {move || open.get().map(|_| view! {
                <div class="menu-catcher" on:pointerdown=move |_| open.set(None)></div>
            })}
            <div class="top-menu" data-menu=Menu::File.key()>
                {menu_button(Menu::File, "File".into_any())}
                <Show when=move || open.get() == Some(Menu::File)>
                    <div class="dropdown" role="menu" aria-label="File" on:keydown=dropdown_keys(Menu::File)>
                        // The menu holds commands only: the project's name heads it, and
                        // the connection's details are a dialog of their own.
                        <Show when=move || project.with(Option::is_some)>
                            <p
                                class="menu-head project-head"
                                title=move || project.with(|p| p.as_ref().map(|p| p.path.clone()).unwrap_or_default())
                            >
                                "Project · "
                                // The name is a file's, so it keeps its own case under the
                                // eyebrow head.
                                <span class="project-name">
                                    {move || project.with(|p| p.as_ref().map(|p| project_name(&p.path)).unwrap_or_default())}
                                </span>
                                <Show when=move || project.with(|p| p.as_ref().is_some_and(|p| p.unsaved))>
                                    <span class="project-unsaved" title="Unsaved changes: File › Save project writes them to the file">
                                        " · unsaved"
                                    </span>
                                </Show>
                            </p>
                            <button class="menuitem" role="menuitem" on:click=move |_| ask_project(ProjectAsk::New)>
                                "New project…"
                            </button>
                            <button class="menuitem" role="menuitem" on:click=move |_| ask_project(ProjectAsk::Open)>
                                "Open project…"
                            </button>
                            <button class="menuitem" role="menuitem" on:click=move |_| save_project()>
                                <span>"Save project"</span>
                                <span class="hint">{if crate::host::on_macos() { "⌘S" } else { "Ctrl+S" }}</span>
                            </button>
                            <button class="menuitem" role="menuitem" on:click=move |_| ask_project(ProjectAsk::SaveAs)>
                                "Save project as…"
                            </button>
                            {move || {
                                let recent: Vec<String> = project.with(|p| {
                                    p.as_ref()
                                        .map(|p| p.recent.iter().filter(|r| **r != p.path).take(5).cloned().collect())
                                        .unwrap_or_default()
                                });
                                (!recent.is_empty()).then(|| view! {
                                    <div class="menu-sep"></div>
                                    <p class="menu-head">"Open recent"</p>
                                    {recent.into_iter().map(|path| {
                                        let title = path.clone();
                                        let name = project_name(&path);
                                        view! {
                                            <button
                                                class="menuitem"
                                                role="menuitem"
                                                title=title
                                                on:click=move |_| open_recent(path.clone())
                                            >
                                                {name}
                                            </button>
                                        }
                                    }).collect_view()}
                                })
                            }}
                            <div class="menu-sep"></div>
                        </Show>
                        {settings.map(|settings| view! {
                            <button
                                class="menuitem"
                                role="menuitem"
                                on:click=move |_| {
                                    open.set(None);
                                    settings.open(SettingsPage::General);
                                }
                            >
                                "Settings…"
                            </button>
                        })}
                        {settings.map(|settings| view! {
                            <button
                                class="menuitem"
                                role="menuitem"
                                on:click=move |_| {
                                    open.set(None);
                                    settings.open(SettingsPage::Video);
                                }
                            >
                                "Video settings…"
                            </button>
                        })}
                        {settings.map(|settings| view! {
                            <button
                                class="menuitem"
                                role="menuitem"
                                on:click=move |_| {
                                    open.set(None);
                                    settings.open(SettingsPage::Plugins);
                                }
                            >
                                "Plugins…"
                            </button>
                        })}
                        <div class="menu-sep"></div>
                        <button
                            class="menuitem"
                            role="menuitem"
                            on:click=move |_| {
                                open.set(None);
                                connection_open.set(true);
                            }
                        >
                            "Connection details…"
                        </button>
                        <button class="menuitem" role="menuitem" on:click=move |_| disconnect.with_value(|d| d())>
                            "Disconnect"
                        </button>
                    </div>
                </Show>
            </div>
            <div class="top-menu" data-menu=Menu::Edit.key()>
                {menu_button(Menu::Edit, "Edit".into_any())}
                <Show when=move || open.get() == Some(Menu::Edit)>
                    <div class="dropdown" role="menu" aria-label="Edit" on:keydown=dropdown_keys(Menu::Edit)>
                        <button
                            class="menuitem"
                            role="menuitem"
                            on:click=move |_| undo_or_redo(HistoryOp::Undo)
                        >
                            <span>"Undo"</span>
                            <span class="hint">"Ctrl+Z"</span>
                        </button>
                        <button
                            class="menuitem"
                            role="menuitem"
                            on:click=move |_| undo_or_redo(HistoryOp::Redo)
                        >
                            <span>"Redo"</span>
                            <span class="hint">"Ctrl+Shift+Z"</span>
                        </button>
                    </div>
                </Show>
            </div>
            {dock.map(|dock| view! {
                <div class="top-menu" data-menu=Menu::View.key()>
                    {menu_button(Menu::View, "View".into_any())}
                    <Show when=move || open.get() == Some(Menu::View)>
                        <div class="dropdown" role="menu" aria-label="View" on:keydown=dropdown_keys(Menu::View)>
                            <p class="menu-head">"PANELS"</p>
                            {PanelId::ALL.into_iter().map(|panel| {
                                let shown = move || dock.with(|d| d.shown(panel));
                                view! {
                                    <button
                                        class="menuitem"
                                        role="menuitemcheckbox"
                                        aria-checked=move || if shown() { "true" } else { "false" }
                                        on:click=move |_| dock.update(|d| d.toggle(panel))
                                    >
                                        <span class="menu-check" aria-hidden="true">
                                            {move || shown().then_some("✓")}
                                        </span>
                                        <span>{panel.title()}</span>
                                    </button>
                                }
                            }).collect_view()}
                            <div class="menu-sep"></div>
                            {scale_row()}
                            <div class="menu-sep"></div>
                            <p class="menu-head">"PROJECTORS"</p>
                            {[("Program", Target::Program), ("Multiview", Target::Multiview)]
                                .into_iter()
                                .flat_map(|(what, target)| {
                                    let windowed = Request { target, full: false, monitor: None };
                                    let full = windowed
                                        .full_screens(&crate::host::monitors())
                                        .into_iter()
                                        .map(move |(on, full)| (format!("{what} full screen{on}"), full));
                                    std::iter::once((format!("{what} in a window"), windowed)).chain(full)
                                })
                                .map(|(label, request)| {
                                view! {
                                    <button
                                        class="menuitem"
                                        role="menuitem"
                                        on:click=move |_| {
                                            open.set(None);
                                            projector::open_and_report(studio, &request);
                                        }
                                    >
                                        {label}
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    </Show>
                </div>
                <div class="top-menu" data-menu=Menu::Layout.key()>
                    {menu_button(Menu::Layout, view! {
                        "Layout: "
                        <span class="layout-name">{move || dock.with(|d| d.current.clone())}</span>
                        <span class="caret">"▾"</span>
                    }.into_any())}
                    <Show when=move || open.get() == Some(Menu::Layout)>
                        <div class="dropdown layouts" role="menu" aria-label="Layout" on:keydown=dropdown_keys(Menu::Layout)>
                            <p class="menu-head">"SAVED LAYOUTS"</p>
                            {move || dock.with(|d| d.saved.iter().map(|l| l.name.clone()).collect::<Vec<_>>())
                                .into_iter()
                                .map(|name| {
                                    let current = {
                                        let name = name.clone();
                                        move || dock.with(|d| d.current == name)
                                    };
                                    let checked = current.clone();
                                    let pick = name.clone();
                                    view! {
                                        <button
                                            class="menuitem"
                                            role="menuitemradio"
                                            aria-checked=move || if checked() { "true" } else { "false" }
                                            on:click=move |_| {
                                                dock.update(|d| d.apply(&pick));
                                                open.set(None);
                                            }
                                        >
                                            <span class="menu-check" aria-hidden="true">
                                                {move || current().then_some("✓")}
                                            </span>
                                            <span>{name}</span>
                                        </button>
                                    }
                                })
                                .collect_view()}
                            <div class="menu-sep"></div>
                            <button
                                class="menuitem"
                                role="menuitem"
                                on:click=move |_| {
                                    dock.update(|d| d.save_as_new());
                                    open.set(None);
                                }
                            >
                                "Save current layout as new"
                            </button>
                            <button
                                class="menuitem"
                                role="menuitem"
                                on:click=move |_| {
                                    dock.update(|d| d.reset());
                                    open.set(None);
                                }
                            >
                                "Reset to default"
                            </button>
                        </div>
                    </Show>
                </div>
            })}
            <div class="top-menu" data-menu=Menu::Help.key()>
                {menu_button(Menu::Help, "Help".into_any())}
                <Show when=move || open.get() == Some(Menu::Help)>
                    <div class="dropdown" role="menu" aria-label="Help" on:keydown=dropdown_keys(Menu::Help)>
                        {Link::MENU.into_iter().map(|link| about::menu_link(link, move || open.set(None))).collect_view()}
                        <div class="menu-sep"></div>
                        // Only the desktop app can ask for releases, so in a browser the
                        // item is off and says where it works, rather than open a dialog
                        // that says so.
                        <button
                            class="menuitem"
                            role="menuitem"
                            disabled=!in_desktop
                            title=(!in_desktop).then_some("Available in the desktop app")
                            on:click=move |_| {
                                open.set(None);
                                update_open.set(true);
                            }
                        >
                            "Check for updates"
                        </button>
                        <button
                            class="menuitem"
                            role="menuitem"
                            on:click=move |_| {
                                open.set(None);
                                about_open.set(true);
                            }
                        >
                            "About JStream"
                        </button>
                    </div>
                </Show>
            </div>
            <Show when=move || about_open.get()>
                <About protocol=protocol close=move || about_open.set(false) />
            </Show>
            <Show when=move || connection_open.get()>
                <ConnectionDialog info=info close=move || connection_open.set(false) />
            </Show>
            <Show when=move || update_open.get()>
                <UpdateDialog close=move || update_open.set(false) />
            </Show>
            {move || unsaved_ask.get().map(|after| view! {
                <UnsavedDialog
                    name=open_name()
                    after=after
                    then=move |discard| {
                        if let Some(after) = unsaved_ask.get_untracked() {
                            unsaved_ask.set(None);
                            proceed(after, discard);
                        }
                    }
                    close=move || {
                        // Cancel on closing the app keeps the window open.
                        if unsaved_ask.get_untracked() == Some(AfterSave::Quit) {
                            crate::host::answer_close(crate::host::CloseAnswer::Cancel);
                        }
                        unsaved_ask.set(None);
                    }
                />
            })}
            <Show when=move || recovered_open.get()>
                <RecoveredDialog name=open_name() close=move || recovered_open.set(false) />
            </Show>
            {move || project_ask.get().map(|(ask, start, folder, discard)| {
                // Open lists the recent projects other than the open one to pick from.
                let recent: Vec<String> = if ask == ProjectAsk::Open {
                    project.with_untracked(|p| {
                        p.as_ref()
                            .map(|p| p.recent.iter().filter(|r| **r != p.path).take(5).cloned().collect())
                            .unwrap_or_default()
                    })
                } else {
                    Vec::new()
                };
                view! {
                <ProjectDialog
                    ask=ask
                    start=start
                    folder=folder
                    recent=recent
                    discard=discard
                    running=running()
                    close=move || project_ask.set(None)
                />
                }
            })}
            <span class="spacer"></span>
            <span
                class="readout"
                title="The program's frame rate while an output runs, video frames the \
                       outputs, recordings and virtual camera dropped since they started \
                       (previews don't count), the share of all CPUs JStream uses, and how \
                       busy JStream keeps the GPU's busiest engine (3D, video encode and \
                       the like), as Task Manager's GPU column counts it, where the \
                       system reports it"
            >
                {move || {
                    let (fps, cpu, gpu) = engine_load.with(|l| (l.fps(), l.cpu(), l.gpu()));
                    let dropped = dropped.with(|d| d.frames()).map(|n| format!("{n} dropped"));
                    [fps, dropped, cpu, gpu].into_iter().flatten().collect::<Vec<_>>().join(" · ")
                }}
            </span>
            <button
                class="header-button studio-mode"
                class:on=move || studio.studio_mode.get()
                aria-pressed=move || studio.studio_mode.get().to_string()
                title=move || if studio.studio_mode.get() {
                    "Studio mode is on: a clicked scene goes on preview. Click to turn it off."
                } else {
                    "Turn studio mode on: set up a scene on preview, then take it to program."
                }
                on:click=move |_| {
                    let on = !studio.studio_mode.get_untracked();
                    studio.set_studio_mode(on);
                    keep_studio_mode(on);
                    // The canvas becomes the preview side: the scene it shows goes on
                    // preview, so the two match from the start.
                    let shown = studio.selection.with_untracked(|s| s.scene.clone());
                    if on
                        && let (Some(open), Some(scene_id)) = (session.get(), shown)
                        && studio.preview.get_untracked().as_ref() != Some(&scene_id)
                    {
                        studio.act(&open, Action::StudioSetPreview { scene_id });
                    }
                }
            >
                "Studio mode"
            </button>
            <button
                class="header-button"
                class:on=move || matches!(record(), RecordButton::Stop(_))
                disabled=move || record() == RecordButton::NoRecording
                title=move || match record() {
                    RecordButton::NoRecording => "Add a recording output first",
                    RecordButton::Stop(_) => "Stop every recording",
                    RecordButton::Start(_) => "Start every recording output",
                }
                on:click=move |_| match record() {
                    RecordButton::Stop(ids) => start_or_stop(ids, false),
                    RecordButton::Start(ids) => start_or_stop(ids, true),
                    RecordButton::NoRecording => {}
                }
            >
                {move || match record() {
                    RecordButton::Stop(_) => "Stop recording",
                    _ => "Record",
                }}
            </button>
            {move || if live().is_empty() {
                view! {
                    <button
                        class="go-live"
                        disabled=move || targets().is_empty()
                        title="Starts every stopped stream output that has its key set"
                        on:click=move |_| start_or_stop(targets(), true)
                    >
                        "Go Live"
                    </button>
                }
                .into_any()
            } else {
                view! {
                    <button class="go-live live" on:click=move |_| start_or_stop(live(), false)>
                        "End stream"
                    </button>
                }
                .into_any()
            }}
        </header>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_control::protocol::{OutputInfo, OutputState, RecordContainer, RtmpTarget};

    fn row(id: &str, kind: OutputKind, state: OutputState) -> OutputRow {
        OutputRow {
            info: OutputInfo {
                output_id: OutputId::new(id),
                kind,
                encoder_profile: None,
                filters: Default::default(),
                video_mix: None,
                audio_buses: vec![jstream_protocol::BusId::master()],
            },
            state,
            key_set: true,
            key_unencrypted_file: None,
            cleartext: false,
            recording_file: None,
            recordings_folder: None,
            failure: None,
        }
    }

    fn record(id: &str, state: OutputState) -> OutputRow {
        row(
            id,
            OutputKind::Record {
                path: "/tmp/show.mp4".into(),
                container: RecordContainer::Mp4,
                folder: false,
            },
            state,
        )
    }

    fn stream(id: &str, state: OutputState) -> OutputRow {
        row(
            id,
            OutputKind::Rtmp {
                target: RtmpTarget::Generic {
                    url: "rtmp://127.0.0.1/live".into(),
                },
            },
            state,
        )
    }

    #[test]
    fn record_starts_stopped_recordings_and_stops_running_ones() {
        assert_eq!(RecordButton::of(&[]), RecordButton::NoRecording);
        assert_eq!(
            RecordButton::of(&[stream("a", OutputState::Stopped)]),
            RecordButton::NoRecording,
            "a stream is not a recording"
        );
        let rows = [
            record("r1", OutputState::Stopped),
            record("r2", OutputState::Failed),
            stream("s", OutputState::Stopped),
        ];
        let ids =
            |names: &[&str]| -> Vec<OutputId> { names.iter().map(|n| OutputId::new(*n)).collect() };
        assert_eq!(
            RecordButton::of(&rows),
            RecordButton::Start(ids(&["r1", "r2"]))
        );
        let rows = [
            record("r1", OutputState::Active),
            record("r2", OutputState::Stopped),
        ];
        assert_eq!(
            RecordButton::of(&rows),
            RecordButton::Stop(ids(&["r1"])),
            "while one records, the button stops it"
        );
    }

    #[test]
    fn the_arrow_keys_move_along_the_bar_and_wrap() {
        let bar = Menu::bar(true);
        assert_eq!(Menu::File.beside(bar, 1), Menu::Edit);
        assert_eq!(Menu::Layout.beside(bar, 1), Menu::Help);
        assert_eq!(Menu::Help.beside(bar, 1), Menu::File);
        assert_eq!(Menu::File.beside(bar, -1), Menu::Help);
        // Without a dock the bar has no View or Layout.
        let bar = Menu::bar(false);
        assert_eq!(Menu::Edit.beside(bar, 1), Menu::Help);
        assert_eq!(Menu::Help.beside(bar, 1), Menu::File);
        assert_eq!(Menu::File.beside(bar, -1), Menu::Help);
    }

    #[test]
    fn the_load_gives_the_frame_rate_and_cpu_between_two_ticks() {
        let at = |elapsed_ms, program_frames, cpu_ms| EngineLoad {
            elapsed_ms,
            program_frames,
            cpu_ms,
            cpus: 4,
            gpu_permille: None,
        };
        let mut l = Load::default();
        l.observe(1, Some(at(1_000, 0, Some(100))));
        assert_eq!((l.fps(), l.cpu()), (None, None), "one tick has no rate");
        // 60 frames and 120 ms of CPU over a second on 4 CPUs.
        l.observe(2, Some(at(2_000, 60, Some(220))));
        assert_eq!(l.fps().as_deref(), Some("60 fps"));
        assert_eq!(l.cpu().as_deref(), Some("CPU 3%"));
        // Idle: no frames drawn, a little CPU, and a host that reads none.
        l.observe(3, Some(at(3_000, 60, Some(230))));
        assert_eq!((l.fps(), l.cpu().as_deref()), (None, Some("CPU <1%")));
        // No CPU time at all over the interval still reads "<1%", never "0%".
        l.observe(4, Some(at(4_000, 60, Some(230))));
        assert_eq!(l.cpu().as_deref(), Some("CPU <1%"));
        l.observe(5, Some(at(5_000, 60, None)));
        assert_eq!(l.cpu(), None);
        // A missed tick still gives the average over the gap.
        l.observe(7, Some(at(7_000, 120, None)));
        assert_eq!(l.fps().as_deref(), Some("30 fps"));
        // An engine restart, or one without a load, clears the readout.
        l.observe(1, Some(at(10, 0, Some(1))));
        assert_eq!((l.fps(), l.cpu()), (None, None));
        l.observe(2, None);
        assert_eq!(l, Load::default());
    }

    #[test]
    fn the_load_shows_the_gpu_share_from_each_tick() {
        let at = |elapsed_ms, gpu_permille| EngineLoad {
            elapsed_ms,
            gpu_permille,
            ..EngineLoad::default()
        };
        let mut l = Load::default();
        l.observe(1, Some(at(1_000, Some(415))));
        assert_eq!(l.gpu().as_deref(), Some("GPU 42%"), "one tick is enough");
        l.observe(2, Some(at(2_000, Some(4))));
        assert_eq!(l.gpu().as_deref(), Some("GPU <1%"));
        l.observe(3, Some(at(3_000, Some(0))));
        assert_eq!(l.gpu().as_deref(), Some("GPU <1%"), "idle, never 0%");
        l.observe(4, Some(at(4_000, Some(1_500))));
        assert_eq!(l.gpu().as_deref(), Some("GPU 100%"), "capped");
        // A host that can't read it: no GPU in the readout.
        l.observe(5, Some(at(5_000, None)));
        assert_eq!(l.gpu(), None);
        l.observe(6, Some(at(6_000, Some(250))));
        l.observe(7, None);
        assert_eq!(l.gpu(), None, "a tick without a load clears it");
    }

    #[test]
    fn dropped_counts_video_frames_while_an_output_runs() {
        let mut d = Dropped::default();
        assert_eq!(d.frames(), None);
        let totals = |capture, render, encode, packets| DropCounts {
            capture_frames: capture,
            render_ticks: render,
            encode_frames: encode,
            output_packets: packets,
            ..DropCounts::default()
        };
        d.observe(4, totals(10, 2, 1, 50), true);
        assert_eq!(d.frames(), Some(0), "counts from the first tick it sees");
        d.observe(5, totals(12, 3, 1, 90), true);
        assert_eq!(d.frames(), Some(3), "packets are not frames");
        d.observe(7, totals(12, 3, 4, 90), true);
        assert_eq!(d.frames(), Some(6), "a missed tick still counts");
        d.observe(1, totals(1, 0, 0, 0), true);
        assert_eq!(
            d.frames(),
            Some(6),
            "an engine restart counts nothing for its tick"
        );
        d.observe(2, totals(0, 0, 0, 0), true);
        assert_eq!(d.frames(), Some(6), "nor does a shrinking total");
    }

    /// With no output or recording running, drops (a preview's work, a capture
    /// starting) show nothing and count toward nothing (#1690).
    #[test]
    fn dropped_shows_nothing_while_no_output_runs() {
        let mut d = Dropped::default();
        let render = |ticks| DropCounts {
            render_ticks: ticks,
            ..DropCounts::default()
        };
        d.observe(1, render(0), false);
        d.observe(2, render(4), false);
        assert_eq!(d.frames(), None, "idle: no readout");
        d.observe(3, render(132), false);
        assert_eq!(d.frames(), None);
        d.observe(4, render(132), true);
        assert_eq!(d.frames(), Some(0), "the idle drops don't carry into a run");
        d.observe(5, render(135), true);
        assert_eq!(d.frames(), Some(3));
        // The interval an output stopped in still counts, then the readout goes.
        d.observe(6, render(137), false);
        assert_eq!(d.frames(), None);
        d.observe(7, render(150), false);
        // The next run starts its count from zero.
        d.observe(8, render(151), true);
        assert_eq!(d.frames(), Some(0));
    }
}
