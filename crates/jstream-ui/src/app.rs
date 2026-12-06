//! The root component: the connect form until a session is open, then the shell (the
//! header over the workspace), or a projector on a projector window's page
//! (`projector.rs`), and the event loop that keeps the shared [`Studio`] state
//! current. Which panel sits where is the workspace's dock (`dock.rs`, `workspace.rs`).

use crate::header::Header;
use crate::hotkeys::Hotkeys;
use crate::menu::{ContextMenu, Menus};
use crate::panels::AddSource;
use crate::panels::add_source::AddSourceDialog;
use crate::panels::agent::ActivityCleared;
use crate::panels::filters::{AddFilter, FilterDialogs, FilterSettings};
use crate::panels::inspector::Folds;
use crate::panels::labels::LabelManager;
use crate::panels::mixer::MixerOrientation;
use crate::panels::scene_properties::{SceneDialog, SceneProperties};
use crate::panels::source_properties::{PropertiesDialog, SourceProperties};
use crate::projector::Projector;
use crate::session::{Session, engine_url_for_page};
use crate::store::Studio;
use crate::workspace::{DockState, Workspace, restore};
use futures_util::StreamExt;
use jstream_control::ControlError;
use jstream_control::protocol::Event;
use leptos::prelude::*;
use leptos::task::spawn_local;

/// Where the connection stands.
#[derive(Clone, Debug, PartialEq)]
enum Status {
    /// No session. Carries why the last one ended or failed, if one did.
    Disconnected(Option<String>),
    /// Connecting and saying `hello`.
    Connecting,
    /// A session is open.
    Connected,
}

/// What the shell shows about the open session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionInfo {
    /// The engine URL the session connected to.
    pub url: String,
    /// The engine's protocol version.
    pub protocol: String,
    /// The client ID the session acts as.
    pub client_id: String,
    /// The last state revision the UI has heard of: `welcome`'s, then each
    /// `state.changed`'s.
    pub rev: String,
}

/// The session the panels work through, provided as context while one is open. `None`
/// otherwise.
#[derive(Clone, Copy)]
pub struct SessionContext(pub StoredValue<Option<Session>, LocalStorage>);

impl SessionContext {
    /// The open session, if there is one.
    pub fn get(&self) -> Option<Session> {
        self.0.get_value()
    }
}

/// A failed connect or `hello`, for the connect form. `Disconnected`'s own message says
/// the connection was "lost", which reads oddly for one that never opened.
fn describe(error: &ControlError) -> String {
    match error {
        ControlError::Disconnected { reason } => reason.clone(),
        other => other.to_string(),
    }
}

/// The engine URL to offer: the page's own host, when the page was served over HTTP.
fn default_engine_url() -> String {
    let location = window().location();
    let protocol = location.protocol().unwrap_or_default();
    let host = location.host().unwrap_or_default();
    engine_url_for_page(&protocol, &host).unwrap_or_default()
}

/// The app: a connect form until a session is open, then the shell.
#[component]
pub fn App() -> impl IntoView {
    // No browser right-click menu or stray text selection on the chrome.
    crate::chrome::install();
    let status = RwSignal::new(Status::Disconnected(None));
    let info = RwSignal::new(SessionInfo::default());
    let session = SessionContext(StoredValue::new_local(None));
    provide_context(session);
    // The URL the open session connected to, so Browse can tell this app's engine
    // from another one (`host::same_engine`).
    let connected = RwSignal::new(String::new());
    provide_context(crate::host::ConnectedEngine(connected));
    let studio = Studio::new();
    provide_context(studio);
    // Bumped each time a session ends, so a stale event loop can tell it is stale.
    let generation = StoredValue::new(0_u64);

    let end_session = move |reason: Option<String>| {
        generation.update_value(|g| *g += 1);
        session.0.set_value(None);
        connected.set(String::new());
        status.set(Status::Disconnected(reason));
    };

    let connect = move |url: String, token: String| {
        status.set(Status::Connecting);
        spawn_local(async move {
            match Session::connect(&url, &token).await {
                Ok(opened) => {
                    let mine = generation.get_value();
                    connected.set(url.clone());
                    info.set(SessionInfo {
                        url,
                        protocol: opened.welcome.protocol.to_string(),
                        client_id: opened.welcome.client_id.to_string(),
                        rev: opened.welcome.rev.to_string(),
                    });
                    let mut events = opened.control.events();
                    studio.reset();
                    studio.load(&opened);
                    // The context holds the only lasting handle: dropping it on Disconnect
                    // drops the connection, which closes the socket and ends `events`.
                    session.0.set_value(Some(opened));
                    status.set(Status::Connected);
                    while let Some(event) = events.next().await {
                        if generation.get_value() != mine {
                            return;
                        }
                        if let Event::StateChanged { rev, .. } = &event {
                            info.update(|info| info.rev = rev.to_string());
                        }
                        if let Some(current) = session.get() {
                            studio.on_event(&current, &event);
                        }
                    }
                    if generation.get_value() == mine {
                        end_session(Some("the connection to the engine closed".into()));
                    }
                }
                Err(error) => status.set(Status::Disconnected(Some(describe(&error)))),
            }
        });
    };

    // A projector window (`projector.rs`) shows one picture instead of the workspace.
    let projector = crate::projector::page_request();
    // Every other page is drawn at this machine's UI scale (`ui_scale.rs`).
    if projector.is_none() {
        crate::ui_scale::UiScale::provide();
    }
    // In the desktop app, connect to its engine at once (`host.rs`). A projector in a
    // browser connects at once too, with the credentials the browser already sends,
    // and shows the connect form if they aren't enough.
    if let Some(engine) = crate::host::desktop() {
        connect(engine.url, engine.token);
        // The monitors the Pop out and Projectors menus offer to fill (`projector.rs`).
        if projector.is_none() {
            leptos::task::spawn_local(crate::host::load_monitors());
        }
    } else if projector.is_some() {
        connect(default_engine_url(), String::new());
    }

    view! {
        <Show
            when=move || status.get() == Status::Connected
            fallback=move || view! { <ConnectForm status=status connect=connect /> }
        >
            {match projector.clone() {
                Some(request) => view! { <Projector request=request /> }.into_any(),
                None => view! { <Shell info=info disconnect=move || end_session(None) /> }.into_any(),
            }}
        </Show>
    }
}

/// The form that opens a session: the engine URL and the control token. The token stays
/// in memory: it is never stored by the page or written to the console. Left empty, the
/// connection relies on the credentials the browser already sends to the engine.
#[component]
fn ConnectForm(
    status: RwSignal<Status>,
    connect: impl Fn(String, String) + Copy + 'static,
) -> impl IntoView {
    let url = RwSignal::new(default_engine_url());
    let token = RwSignal::new(String::new());
    let busy = move || status.get() == Status::Connecting;
    // The fields are in no form element: browsers offer to save a password when a form
    // with a password field is submitted. A click or Enter connects instead.
    let submit = move || connect(url.get_untracked(), token.get_untracked());
    let problem = move || match status.get() {
        Status::Disconnected(Some(reason)) => Some(reason),
        _ => None,
    };
    view! {
        <main class="connect">
            <h1>"JStream"</h1>
            <div
                class="fields"
                on:keydown=move |event| {
                    if event.key() == "Enter" && !busy() {
                        event.prevent_default();
                        submit();
                    }
                }
            >
                <label>
                    "Engine URL"
                    <input
                        type="text"
                        name="engine-url"
                        placeholder="ws://127.0.0.1:4455"
                        bind:value=url
                    />
                </label>
                <label>
                    "Control token"
                    <input
                        type="password"
                        name="control-token-entry"
                        autocomplete="off"
                        spellcheck="false"
                        placeholder="Not needed if the browser already signed in"
                        bind:value=token
                    />
                </label>
                <button type="button" class="primary" disabled=busy on:click=move |_| submit()>
                    {move || if busy() { "Connecting…" } else { "Connect" }}
                </button>
            </div>
            {move || problem().map(|reason| view! { <p class="problem" role="alert">{reason}</p> })}
        </main>
    }
}

/// How long a toast shows, in milliseconds.
const TOAST_MS: u64 = 4_500;

/// How long a toast with buttons shows, in milliseconds: long enough to reach one.
const TOAST_ACTIONS_MS: u64 = 10_000;

/// The toast: one confirmation at a time, bottom centre, gone after [`TOAST_MS`]. A new
/// one replaces it and restarts the time. Failures stay in the problem bar instead,
/// until dismissed.
#[component]
fn Toast() -> impl IntoView {
    let studio = expect_context::<Studio>();
    Effect::new(move |_| {
        let Some((shown, buttons)) = studio
            .toast
            .with(|t| t.as_ref().map(|t| (t.n, !t.actions.is_empty())))
        else {
            return;
        };
        set_timeout(
            move || {
                if studio
                    .toast
                    .try_with_untracked(|t| t.as_ref().map(|t| t.n))
                    .flatten()
                    == Some(shown)
                {
                    studio.toast.set(None);
                }
            },
            std::time::Duration::from_millis(if buttons { TOAST_ACTIONS_MS } else { TOAST_MS }),
        );
    });
    // The live region stays in the page and only its text changes, so screen readers
    // announce each toast.
    view! {
        <div class="toast-region" role="status">
            {move || {
                studio
                    .toast
                    .get()
                    .map(|toast| {
                        let buttons = toast
                            .actions
                            .into_iter()
                            .map(|action| {
                                let run = action.run;
                                view! {
                                    <button
                                        type="button"
                                        class="toast-action"
                                        on:click=move |_| {
                                            run();
                                            studio.toast.set(None);
                                        }
                                    >
                                        {action.label}
                                    </button>
                                }
                            })
                            .collect_view();
                        view! { <div class="toast"><span class="toast-text">{toast.text}</span>{buttons}</div> }
                    })
            }}
        </div>
    }
}

/// The workspace: the header bar over the dock zones and the preview canvas
/// (`workspace.rs`). The dock is the browser's kept one, or the Editing layout.
#[component]
fn Shell(info: RwSignal<SessionInfo>, disconnect: impl Fn() + 'static) -> impl IntoView {
    let studio = expect_context::<Studio>();
    provide_context(DockState(RwSignal::new(restore())));
    provide_context(Menus::new());
    provide_context(crate::clipboard::Clipboard::new());
    provide_context(crate::clipboard::FilterClip(RwSignal::new(None)));
    provide_context(crate::clipboard::TransformClip(RwSignal::new(None)));
    provide_context(AddSourceDialog::new());
    provide_context(crate::project::OpenProject::new());
    // The Show panel's state lives with the shell, so the Inspector reads what it
    // selected and closing the panel keeps its view.
    provide_context(crate::panels::show::ShowPanel::connected(
        studio,
        expect_context::<SessionContext>(),
    ));
    provide_context(PropertiesDialog::new());
    provide_context(SceneDialog::new());
    provide_context(crate::panels::automation::ShowMotion::new());
    provide_context(FilterDialogs::new());
    provide_context(Folds::restore());
    provide_context(LabelManager::new());
    provide_context(MixerOrientation::new());
    provide_context(ActivityCleared::new());
    provide_context(crate::canvas::taps::PreviewTaps::new());
    // The transitions state studio mode's controls and the Transitions panel share.
    crate::panels::studio::provide_transitions();
    // Each dialog's place for this page. Not the engine's UI settings.
    provide_context(crate::dialog::DialogPlaces::new());
    provide_context(crate::settings::SettingsDialog::new());
    // A right-click on a setting opens its control menu, and the Map control dialog.
    let control_menu = crate::panels::learn::ControlMenuAt::new();
    provide_context(control_menu);
    // Copy value and Paste value in a setting's control menu.
    provide_context(crate::panels::learn::ValueClipboard::new());
    provide_context(crate::panels::map_control::MapControlDialog::new());
    // Mapping mode: the armed source, and the drag on a setting that maps it.
    provide_context(crate::panels::mapping_mode::MappingMode::new());
    provide_context(crate::panels::mapping_mode::MapPick::new());
    view! {
        <div class="shell" on:contextmenu=move |event| { crate::panels::learn::row_context(control_menu, &event); }>
            <Header info=info disconnect=disconnect />
            <crate::updates::LaunchNotice />
            {move || studio.problem.get().map(|problem| view! {
                <div class="problem-bar" role="alert">
                    <span>{problem}</span>
                    <button on:click=move |_| studio.problem.set(None)>"Dismiss"</button>
                </div>
            })}
            <crate::panels::mapping_mode::MappingBar />
            <crate::panels::mapping_mode::PickBar />
            <Workspace />
            <Toast />
            <Hotkeys />
            <AddSource />
            <SourceProperties />
            <SceneProperties />
            // The Add filter dialog opens over the Filters window, so it comes after.
            <FilterSettings />
            <AddFilter />
            <crate::settings::Settings />
            <crate::panels::map_control::MapControlHost />
            <crate::agents::AgentPrompt />
            <crate::device_asks::DevicePrompt />
            <ContextMenu />
        </div>
    }
}
