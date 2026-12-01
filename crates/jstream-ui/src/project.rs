//! Projects in the File menu (ADR-0121): New project…, Open project…, Save project
//! (Ctrl+S), Save project as…, the recent projects, and the open project's name, marked
//! while it has unsaved changes.
//!
//! The project file changes only when the person saves (ADR-0298): edits change the
//! engine's collection, and the engine keeps them beside the file until then. So New,
//! Open and Open recent ask first, while there are unsaved changes, whether to save them
//! ([`UnsavedDialog`]), and so does closing the desktop app. A project that opens with
//! changes the engine restored from a run that ended without saving them says so once
//! ([`RecoveredDialog`]), and offers to drop them.
//!
//! The engine says which file it saves to (`collection.info`) and tells every client
//! when that changes (`collection.file_changed`), so the menu follows a switch made by
//! another client or an agent. An engine with no collection file answers `unsupported`,
//! and the menu then offers none of this.
//!
//! A path is a path on the engine's machine. The dialog takes it typed, and offers
//! Browse… where the page runs in the desktop app connected to its own engine.
//!
//! Docs: crates/jstream-ui/README.md#design, docs/UI-FEATURES.md#header

use crate::app::SessionContext;
use crate::browse::{BrowseKind, browse_button, file_name};
use crate::dialog::Modal;
use crate::icons::Icon;
use crate::store::Studio;
use jstream_control::protocol::{Action, Call, CallResult, Query, QueryResult};
use jstream_control::{Control, ControlError};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos::wasm_bindgen::JsCast;

/// The project the engine saves to, and the ones opened before it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Project {
    /// The open project's file, on the engine's machine.
    pub path: String,
    /// The projects opened most recently, most recent first, the open one among them.
    pub recent: Vec<String>,
    /// Whether the collection has changes the file doesn't hold yet.
    pub unsaved: bool,
    /// Whether those changes were restored from a run that ended without saving them,
    /// with nothing changed since.
    pub recovered: bool,
}

/// The open project, provided by the shell: `None` until `collection.info` answers, and
/// while the engine has no collection file.
#[derive(Clone, Copy)]
pub struct OpenProject(pub RwSignal<Option<Project>>);

impl OpenProject {
    /// An empty one.
    pub fn new() -> Self {
        OpenProject(RwSignal::new(None))
    }
}

impl Default for OpenProject {
    fn default() -> Self {
        Self::new()
    }
}

/// The folder `collection` asset paths are relative to: the open project's, or else the
/// one the desktop app named at start. `open` is read from the context when the caller
/// is drawn, since an event handler has none.
pub fn collection_folder(open: Option<OpenProject>) -> Option<String> {
    open.and_then(|open| {
        open.0
            .with_untracked(|p| p.as_ref().map(|p| folder_of(&p.path)))
    })
    .filter(|folder| !folder.is_empty())
    .or_else(|| crate::host::desktop_host().and_then(|host| host.collection))
}

/// What a project is called in the menu: its file name without `.json`.
pub fn project_name(path: &str) -> String {
    let name = file_name(path);
    match name.len().checked_sub(5) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".json") => {
            name[..at].to_owned()
        }
        _ => name,
    }
}

/// The folder `path` is in, with no trailing separator; empty for a bare name.
pub fn folder_of(path: &str) -> String {
    let path = path.trim().trim_end_matches(['/', '\\']);
    match path.rfind(['/', '\\']) {
        Some(0) => path[..1].to_owned(),
        Some(at) => path[..at].to_owned(),
        None => String::new(),
    }
}

/// `name` in `folder`, with the folder's own separator.
pub fn in_folder(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        return name.to_owned();
    }
    let sep = if folder.contains('\\') { '\\' } else { '/' };
    let folder = folder.trim_end_matches(['/', '\\']);
    format!("{folder}{sep}{name}")
}

/// `path` as typed, trimmed, with `.json` added when its file name has no extension.
pub fn with_extension(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() || file_name(path).contains('.') {
        return path.to_owned();
    }
    format!("{path}.json")
}

/// What the dialog does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectAsk {
    /// `collection.new`.
    New,
    /// `collection.open`.
    Open,
    /// `collection.save_as`.
    SaveAs,
}

impl ProjectAsk {
    fn title(self) -> &'static str {
        match self {
            ProjectAsk::New => "New project",
            ProjectAsk::Open => "Open project",
            ProjectAsk::SaveAs => "Save project as",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            ProjectAsk::New => "Create",
            ProjectAsk::Open => "Open",
            ProjectAsk::SaveAs => "Save",
        }
    }

    /// The folder the dialogs browse in while the field names none: the open project's,
    /// so Open looks where Save as and New put files.
    pub fn browse_folder(open: Option<&str>) -> String {
        open.map(folder_of).unwrap_or_default()
    }

    /// The path the field starts with, beside the open project.
    pub fn suggested(self, open: Option<&str>) -> String {
        let folder = open.map(folder_of).unwrap_or_default();
        match self {
            ProjectAsk::New => in_folder(&folder, "Untitled.json"),
            ProjectAsk::Open => String::new(),
            ProjectAsk::SaveAs => {
                let name = open.map(project_name).unwrap_or_else(|| "Project".into());
                in_folder(&folder, &format!("{name} copy.json"))
            }
        }
    }

    /// The call it sends for `path`, dropping the open project's unsaved changes when
    /// `discard` (the person chose Don't save).
    pub fn action(self, path: String, discard: bool) -> Action {
        match self {
            ProjectAsk::New => Action::CollectionNew {
                path,
                discard_unsaved: discard,
            },
            ProjectAsk::Open => Action::CollectionOpen {
                path,
                discard_unsaved: discard,
            },
            ProjectAsk::SaveAs => Action::CollectionSaveAs { path },
        }
    }

    /// Whether it replaces the open project, so unsaved changes are asked about first.
    pub fn switches(self) -> bool {
        self != ProjectAsk::SaveAs
    }

    /// What a switch costs, when outputs are running: an open and a new stop them.
    pub fn warning(self, running: usize) -> Option<String> {
        if self == ProjectAsk::SaveAs {
            return None;
        }
        let lead = if self == ProjectAsk::New {
            "A new project"
        } else {
            "Opening a project"
        };
        let stops = match running {
            0 => String::new(),
            1 => "stops the running output and ".into(),
            n => format!("stops the {n} running outputs and "),
        };
        Some(format!(
            "{lead} {stops}clears undo history for everyone connected."
        ))
    }
}

/// `collection.info`, or `None` when the engine has no collection file or is older
/// than 0.94.
pub async fn info(control: &dyn Control) -> Option<Project> {
    let answer = control
        .call(Call::Query {
            query: Query::CollectionInfo,
        })
        .await
        .ok()?;
    match answer.result {
        CallResult::Query {
            result:
                QueryResult::CollectionInfo {
                    path,
                    recent,
                    unsaved,
                    recovered,
                },
        } => Some(Project {
            path,
            recent,
            unsaved,
            recovered,
        }),
        _ => None,
    }
}

/// Sends `ask` for `path` and says what went wrong, if anything.
async fn send(
    control: &dyn Control,
    ask: ProjectAsk,
    path: String,
    discard: bool,
) -> Result<(), String> {
    control
        .call(Call::Action {
            action: ask.action(path, discard),
        })
        .await
        .map(drop)
        .map_err(|error| describe(ask, &error))
}

/// `collection.save`, or what went wrong.
async fn save(control: &dyn Control) -> Result<(), String> {
    control
        .call(Call::Action {
            action: Action::CollectionSave,
        })
        .await
        .map(drop)
        .map_err(|error| format!("The project wasn't saved: {error}"))
}

/// Saves the open project at once, as File › Save project and Ctrl+S do, and says so.
pub fn save_now(session: Option<crate::session::Session>, studio: Studio, name: String) {
    let Some(session) = session else {
        return;
    };
    spawn_local(async move {
        match save(&*session.control).await {
            Ok(()) => studio.notify(format!("Saved {name}")),
            Err(problem) => {
                studio.problem.try_set(Some(problem));
            }
        }
    });
}

/// Whether a key press is Ctrl+S (⌘S on macOS): File › Save project.
pub fn is_save_key(key: &str, ctrl: bool, meta: bool, alt: bool, shift: bool) -> bool {
    (ctrl || meta) && !alt && !shift && key.eq_ignore_ascii_case("s")
}

/// What waits on the answer to "Save changes?": the step the person took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterSave {
    /// New project… or Open project…: its dialog opens next.
    Ask(ProjectAsk),
    /// A project from Open recent.
    Recent(String),
    /// Closing the desktop app.
    Quit,
}

impl AfterSave {
    /// What Don't save says it gives up for.
    fn verb(&self) -> &'static str {
        match self {
            AfterSave::Ask(ProjectAsk::New) => "starting a new project",
            AfterSave::Ask(_) | AfterSave::Recent(_) => "opening another project",
            AfterSave::Quit => "closing JStream",
        }
    }
}

/// "Save changes to … ?": Save saves and then goes on, Don't save goes on dropping the
/// changes, Cancel stays. `then` gets whether the changes are dropped, and closes the
/// dialog itself.
#[component]
pub fn UnsavedDialog(
    /// The open project's name.
    name: String,
    /// What the person was doing.
    after: AfterSave,
    /// Closes the dialog and goes on, dropping the unsaved changes when given `true`.
    then: impl Fn(bool) + Copy + Send + Sync + 'static,
    /// Closes the dialog without going on: Cancel.
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let session = use_context::<SessionContext>().and_then(|s| s.get());
    let control = StoredValue::new_local(session.map(|session| session.control));
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let save_then = move || {
        let Some(control) = control.get_value() else {
            return;
        };
        busy.set(true);
        problem.set(None);
        spawn_local(async move {
            let saved = save(&*control).await;
            busy.try_set(false);
            match saved {
                Ok(()) => then(false),
                Err(reason) => {
                    problem.try_set(Some(reason));
                }
            }
        });
    };
    let detail = format!(
        "{name} has changes that aren't saved. If you don't save them before {}, they're lost.",
        after.verb()
    );
    view! {
        <Modal label="Save changes" class="project-dialog unsaved-dialog" cancel=close>
            <div class="modal-header">
                <div class="modal-titles">
                    <h2 class="modal-title">{format!("Save changes to {name}?")}</h2>
                </div>
                <button type="button" class="modal-close" aria-label="Close" on:click=move |_| close()>"×"</button>
            </div>
            <div class="project-body">
                <p>{detail}</p>
                {move || problem.get().map(|text| view! { <p class="project-problem" role="alert">{text}</p> })}
            </div>
            <div class="modal-footer">
                <button type="button" on:click=move |_| close()>"Cancel"</button>
                <button
                    type="button"
                    class="danger"
                    disabled=move || busy.get()
                    on:click=move |_| then(true)
                >
                    "Don't save"
                </button>
                <button
                    type="button"
                    class="primary"
                    data-primary
                    disabled=move || busy.get()
                    on:click=move |_| save_then()
                >
                    "Save"
                </button>
            </div>
        </Modal>
    }
}

/// Said once when a project opens with changes the engine restored from a run that ended
/// without saving them: Keep carries on with them, unsaved; Discard changes loads the
/// saved file again (`collection.revert`).
#[component]
pub fn RecoveredDialog(
    /// The open project's name.
    name: String,
    /// Closes the dialog.
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let session = use_context::<SessionContext>().and_then(|s| s.get());
    let studio = expect_context::<Studio>();
    let control = StoredValue::new_local(session.map(|session| session.control));
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let discard = move || {
        let Some(control) = control.get_value() else {
            return;
        };
        busy.set(true);
        problem.set(None);
        spawn_local(async move {
            let reverted = control
                .call(Call::Action {
                    action: Action::CollectionRevert,
                })
                .await;
            busy.try_set(false);
            match reverted {
                Ok(_) => {
                    studio.notify("Went back to the saved project".to_owned());
                    close();
                }
                Err(error) => {
                    problem.try_set(Some(format!("The changes weren't discarded: {error}")));
                }
            }
        });
    };
    let detail = format!(
        "JStream didn't close normally, so it brought back the changes to {name} that \
         weren't saved. Keep them and save when you're ready, or discard them to go back to \
         the saved project."
    );
    view! {
        <Modal label="Unsaved changes restored" class="project-dialog unsaved-dialog" cancel=close>
            <div class="modal-header">
                <div class="modal-titles">
                    <h2 class="modal-title">"Unsaved changes restored"</h2>
                </div>
                <button type="button" class="modal-close" aria-label="Close" on:click=move |_| close()>"×"</button>
            </div>
            <div class="project-body">
                <p>{detail}</p>
                {move || problem.get().map(|text| view! { <p class="project-problem" role="alert">{text}</p> })}
            </div>
            <div class="modal-footer">
                <button type="button" class="danger" disabled=move || busy.get() on:click=move |_| discard()>
                    "Discard changes"
                </button>
                <button type="button" class="primary" data-primary on:click=move |_| close()>
                    "Keep them"
                </button>
            </div>
        </Modal>
    }
}

/// A refused call, as the dialog says it.
fn describe(ask: ProjectAsk, error: &ControlError) -> String {
    match error
        .protocol()
        .map(jstream_control::protocol::ProtocolError::code)
    {
        Some("already_exists") if ask != ProjectAsk::Open => {
            "A file is already there. Projects are only saved to new files, so pick another name."
                .into()
        }
        _ => error.to_string(),
    }
}

/// Opens `path` at once, as Open recent does when nothing is running, dropping the open
/// project's unsaved changes when `discard`.
pub fn open_now(
    session: Option<crate::session::Session>,
    studio: Studio,
    path: String,
    discard: bool,
) {
    let Some(session) = session else {
        return;
    };
    let name = project_name(&path);
    spawn_local(async move {
        match send(&*session.control, ProjectAsk::Open, path, discard).await {
            Ok(()) => studio.notify(format!("Opened {name}")),
            Err(problem) => {
                studio.problem.try_set(Some(problem));
            }
        }
    });
}

/// The New, Open and Save as dialog.
#[component]
pub fn ProjectDialog(
    /// What it does.
    ask: ProjectAsk,
    /// The path the field starts with.
    start: String,
    /// The folder Browse… opens in while the field names none: the open project's.
    #[prop(optional)]
    folder: String,
    /// How many outputs are running, which an open or a new stops.
    running: usize,
    /// The projects opened recently, most recent first, which Open lists to pick from.
    #[prop(optional)]
    recent: Vec<String>,
    /// Drop the open project's unsaved changes: the person chose Don't save.
    #[prop(optional)]
    discard: bool,
    /// Closes the dialog.
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let session = use_context::<SessionContext>().and_then(|s| s.get());
    let studio = expect_context::<Studio>();
    let path = RwSignal::new(start);
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let control = StoredValue::new_local(session.map(|session| session.control));
    let submit = move || {
        let target = with_extension(&path.get_untracked());
        if target.is_empty() || busy.get_untracked() {
            return;
        }
        let Some(control) = control.get_value() else {
            return;
        };
        busy.set(true);
        problem.set(None);
        spawn_local(async move {
            let name = project_name(&target);
            let sent = send(&*control, ask, target, discard).await;
            busy.try_set(false);
            match sent {
                Ok(()) => {
                    studio.notify(match ask {
                        ProjectAsk::New => format!("Created {name}"),
                        ProjectAsk::Open => format!("Opened {name}"),
                        ProjectAsk::SaveAs => format!("Saved as {name}"),
                    });
                    close();
                }
                Err(reason) => {
                    problem.try_set(Some(reason));
                }
            }
        });
    };
    let kind = if ask == ProjectAsk::Open {
        BrowseKind::Open
    } else {
        BrowseKind::Save
    };
    let browse = browse_button(
        kind,
        vec!["json".into()],
        ask.title().to_owned(),
        || true,
        move || file_name(&path.get_untracked()),
        move || {
            let typed = folder_of(&path.get_untracked());
            if typed.is_empty() {
                folder.clone()
            } else {
                typed
            }
        },
        move |picked: String| path.set(picked),
    );
    let warning = ask.warning(running);
    view! {
        <Modal label=ask.title() class="project-dialog" cancel=close>
            <div class="modal-header">
                <div class="modal-titles">
                    <h2 class="modal-title">{ask.title()}</h2>
                </div>
                <button type="button" class="modal-close" aria-label="Close" on:click=move |_| close()>"×"</button>
            </div>
            <div class="project-body">
                {(!recent.is_empty()).then(|| {
                    // One tab stop: the picked row, or the first while none is.
                    let listed = StoredValue::new(recent.clone());
                    view! {
                    <div class="project-recent">
                        <p class="eyebrow">"Recent"</p>
                        <ul role="listbox" aria-label="Recent projects">
                            {recent.clone().into_iter().enumerate().map(|(index, file)| {
                                let name = project_name(&file);
                                let folder = folder_of(&file);
                                let chosen = file.clone();
                                let opened = file.clone();
                                let picked = file.clone();
                                let picked_tab = file.clone();
                                view! {
                                    <li
                                        role="option"
                                        class="project-recent-item"
                                        tabindex=move || {
                                            let picked_here = path.with(|p| *p == picked_tab);
                                            let none = path.with(|p| listed.with_value(|l| !l.contains(p)));
                                            if picked_here || (none && index == 0) { "0" } else { "-1" }
                                        }
                                        title=file.clone()
                                        aria-selected=move || (path.with(|p| *p == picked)).to_string()
                                        on:click=move |_| path.set(chosen.clone())
                                        on:dblclick=move |_| {
                                            path.set(opened.clone());
                                            submit();
                                        }
                                        on:keydown={
                                            let file = file.clone();
                                            move |event: leptos::ev::KeyboardEvent| {
                                                match event.key().as_str() {
                                                    // Enter opens it, as a double-click does.
                                                    "Enter" => {
                                                        event.prevent_default();
                                                        path.set(file.clone());
                                                        submit();
                                                    }
                                                    " " => {
                                                        event.prevent_default();
                                                        path.set(file.clone());
                                                    }
                                                    "ArrowDown" | "ArrowUp" => {
                                                        event.prevent_default();
                                                        let row = event
                                                            .current_target()
                                                            .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
                                                        let next = row.and_then(|row| {
                                                            if event.key() == "ArrowDown" {
                                                                row.next_element_sibling()
                                                            } else {
                                                                row.previous_element_sibling()
                                                            }
                                                        });
                                                        if let Some(next) = next {
                                                            if let Some(file) = next.get_attribute("title") {
                                                                path.set(file);
                                                            }
                                                            if let Ok(next) = next.dyn_into::<web_sys::HtmlElement>() {
                                                                let _ = next.focus();
                                                            }
                                                        }
                                                    }
                                                    _ => {}
                                                }
                                            }
                                        }
                                    >
                                        <Icon name="file" size=16 />
                                        <span class="project-recent-name">{name}</span>
                                        <span class="project-recent-folder">{folder}</span>
                                    </li>
                                }
                            }).collect_view()}
                        </ul>
                    </div>
                    }
                })}
                <div class="prop-grid">
                    <div class="prop-row">
                        <label class="prop-label" for="project-path">"Location"</label>
                        <div class="prop-control wide">
                            <span class="path-row grow">
                                <input
                                    id="project-path"
                                    type="text"
                                    spellcheck="false"
                                    placeholder="/path/to/show.json"
                                    prop:value=move || path.get()
                                    on:input=move |event| path.set(event_target_value(&event))
                                />
                                {browse}
                            </span>
                            <p class="help">
                                {if ask == ProjectAsk::Open {
                                    "A project file on the engine's computer."
                                } else {
                                    "On the engine's computer. A project is saved only to a new file, never over one."
                                }}
                            </p>
                        </div>
                    </div>
                </div>
                {warning.map(|text| view! {
                    <p class="callout" class:warn={running > 0}>
                        <Icon name="info" size=16 />
                        <span>{text}</span>
                    </p>
                })}
                {move || problem.get().map(|text| view! { <p class="project-problem" role="alert">{text}</p> })}
            </div>
            <div class="modal-footer">
                <button type="button" on:click=move |_| close()>"Cancel"</button>
                <button
                    type="button"
                    class="primary"
                    data-primary
                    disabled=move || busy.get() || path.with(|p| p.trim().is_empty())
                    on:click=move |_| submit()
                >
                    {ask.verb()}
                </button>
            </div>
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_is_named_by_its_file() {
        assert_eq!(project_name("/home/me/shows/Talk.json"), "Talk");
        assert_eq!(project_name(r"C:\Shows\Weekly.JSON"), "Weekly");
        assert_eq!(project_name("/home/me/notes"), "notes");
        assert_eq!(project_name("/x/.json"), "");
    }

    #[test]
    fn paths_get_a_json_extension_and_a_folder() {
        assert_eq!(with_extension(" /a/show "), "/a/show.json");
        assert_eq!(with_extension("/a/show.json"), "/a/show.json");
        assert_eq!(with_extension("/a/show.v2"), "/a/show.v2");
        assert_eq!(with_extension(""), "");
        assert_eq!(folder_of("/a/b/show.json"), "/a/b");
        assert_eq!(folder_of(r"C:\Shows\show.json"), r"C:\Shows");
        assert_eq!(folder_of("/show.json"), "/");
        assert_eq!(in_folder(r"C:\Shows", "a.json"), r"C:\Shows\a.json");
        assert_eq!(in_folder("/", "a.json"), "/a.json");
    }

    #[test]
    fn dialogs_start_beside_the_open_project() {
        let open = Some("/home/me/shows/talk.json");
        assert_eq!(
            ProjectAsk::SaveAs.suggested(open),
            "/home/me/shows/talk copy.json"
        );
        assert_eq!(
            ProjectAsk::New.suggested(open),
            "/home/me/shows/Untitled.json"
        );
        assert_eq!(ProjectAsk::Open.suggested(open), "");
        // Open's field starts empty, but Browse… opens where Save as saved (alpha.6
        // Windows pass: it opened in Documents while Save as wrote to AppData).
        assert_eq!(ProjectAsk::browse_folder(open), "/home/me/shows");
        assert_eq!(ProjectAsk::browse_folder(None), "");
        assert_eq!(
            ProjectAsk::SaveAs.action("/p.json".into(), true),
            Action::CollectionSaveAs {
                path: "/p.json".into()
            }
        );
        assert_eq!(
            ProjectAsk::Open.action("/p.json".into(), true),
            Action::CollectionOpen {
                path: "/p.json".into(),
                discard_unsaved: true,
            }
        );
        assert!(ProjectAsk::New.switches() && !ProjectAsk::SaveAs.switches());
    }

    #[test]
    fn a_switch_says_what_it_stops() {
        assert_eq!(ProjectAsk::SaveAs.warning(3), None);
        assert!(
            ProjectAsk::Open
                .warning(2)
                .is_some_and(|w| w.starts_with("Opening a project stops the 2 running outputs"))
        );
        assert!(
            ProjectAsk::New
                .warning(0)
                .is_some_and(|w| w == "A new project clears undo history for everyone connected.")
        );
    }

    #[test]
    fn ctrl_s_saves_and_nothing_else_does() {
        assert!(is_save_key("s", true, false, false, false));
        assert!(is_save_key("S", false, true, false, false), "⌘S on macOS");
        assert!(
            !is_save_key("s", false, false, false, false),
            "a plain s is typing"
        );
        assert!(
            !is_save_key("s", true, false, false, true),
            "Ctrl+Shift+S is not Save"
        );
        assert!(!is_save_key("s", true, false, true, false));
        assert!(!is_save_key("d", true, false, false, false));
    }

    #[test]
    fn dont_save_names_what_it_gives_the_changes_up_for() {
        assert_eq!(AfterSave::Quit.verb(), "closing JStream");
        assert_eq!(
            AfterSave::Ask(ProjectAsk::New).verb(),
            "starting a new project"
        );
        assert_eq!(
            AfterSave::Recent("/a.json".into()).verb(),
            "opening another project"
        );
    }
}
