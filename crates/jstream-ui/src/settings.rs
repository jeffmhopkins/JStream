//! The application Settings dialog (docs/UI-FEATURES.md#header): one dialog for the
//! settings that belong to the application rather than to a scene or a selected item,
//! with its pages listed on the left, as OBS's Settings has them.
//!
//! - **General** holds "Check for updates" (`updates.rs`), "Ask before connecting" for a
//!   new agent (`agents.rs`) and "Keep ready" with its memory limit (`warm.rs`).
//! - **Video** is the canvas size, frame rate and blending (`video_settings.rs`), as
//!   OBS's Settings has Video. It is the one page that is a draft: the footer reads
//!   Cancel and Save while it is shown or holds a change, since a new canvas or rate is
//!   heavy, and every other page applies each change at once, with Close.
//! - **3D rendering** holds one switch per costly 3D effect, for every scene at once
//!   (`rendering.rs`, ADR-0170 decision 1).
//! - **Audio** holds the Audio plugins section: where the engine looks for CLAP audio
//!   effects, what it found and Rescan (`clap_plugins.rs`).
//! - **JTunnel** is everything about receiving from JTunnel senders (`jtunnel.rs`): in
//!   the desktop app "Receive from JTunnel senders", the connection, the accepted
//!   senders and those heard on the network; everywhere, the receiver's statistics.
//! - **Keys & MIDI** lists every key and MIDI trigger with the actions each runs, in
//!   order, and adds, unbinds and removes them (`panels/triggers.rs`, ADR-0208).
//! - **Plugins** is the WASM automation plugins' list, install and permissions
//!   (`plugins.rs`).
//! - **Devices** pairs remote browsers and lists the paired devices (`pairing.rs`),
//!   when a server in front of the engine pairs them. In the desktop app it starts with
//!   "Allow devices on my network", then a link to the JTunnel page (`jtunnel.rs`),
//!   then "Control PTZ cameras" (`ptz_cameras.rs`), then "Accept a PTZ controller"
//!   (`ptz_controllers.rs`).
//!
//! The shell provides [`SettingsDialog`] as a context, so a menu item or a notice can
//! open the dialog on the page it is about. The dialog shows one page at a time; a page
//! reads what it shows each time it is opened.
//!
//! Docs: crates/jstream-ui/README.md#design, docs/UI-FEATURES.md#header

use crate::app::SessionContext;
use crate::clap_plugins::ClapPlugins;
use crate::dialog::Modal;
use crate::pairing::{NetworkAccessSetting, Pairing};
use crate::plugins::Plugins;
use crate::store::Studio;
use crate::updates::LaunchCheckSetting;
use crate::video_settings::{VideoDraft, VideoPage};
use leptos::prelude::*;

/// A page of the Settings dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    /// Settings that fit no other page: the launch update check.
    General,
    /// The canvas size, frame rate and blending.
    Video,
    /// Audio: the CLAP audio plugins the engine scans for.
    Audio,
    /// Receiving from JTunnel senders: the setting, the connection and the counts.
    Jtunnel,
    /// The WASM automation plugins.
    Plugins,
    /// Pairing remote browsers, and the paired devices.
    Devices,
    /// The 3D rendering switches (ADR-0170 decision 1).
    Rendering,
    /// Every key and MIDI trigger and the actions it runs (ADR-0208).
    Keys,
}

impl SettingsPage {
    /// Every page, in the order the dialog lists them.
    pub const ALL: [SettingsPage; 8] = [
        SettingsPage::General,
        SettingsPage::Video,
        SettingsPage::Rendering,
        SettingsPage::Audio,
        SettingsPage::Jtunnel,
        SettingsPage::Keys,
        SettingsPage::Plugins,
        SettingsPage::Devices,
    ];

    /// The page's name in the list and over the page.
    pub fn title(self) -> &'static str {
        match self {
            SettingsPage::General => "General",
            SettingsPage::Video => "Video",
            SettingsPage::Audio => "Audio",
            SettingsPage::Jtunnel => "JTunnel",
            SettingsPage::Plugins => "Plugins",
            SettingsPage::Devices => "Devices",
            SettingsPage::Rendering => "3D rendering",
            SettingsPage::Keys => "Keys & MIDI",
        }
    }

    /// A stable key for the page, for tests and styles.
    pub fn key(self) -> &'static str {
        match self {
            SettingsPage::General => "general",
            SettingsPage::Video => "video",
            SettingsPage::Audio => "audio",
            SettingsPage::Jtunnel => "jtunnel",
            SettingsPage::Plugins => "plugins",
            SettingsPage::Devices => "devices",
            SettingsPage::Rendering => "rendering",
            SettingsPage::Keys => "keys",
        }
    }

    /// The page before or after this one in the list, wrapping at either end.
    pub fn step(self, forward: bool) -> SettingsPage {
        let n = Self::ALL.len();
        let at = Self::ALL.iter().position(|p| *p == self).unwrap_or(0);
        let next = if forward {
            (at + 1) % n
        } else {
            (at + n - 1) % n
        };
        Self::ALL[next]
    }
}

/// Whether the Settings dialog is open, and on which page. The shell provides it.
#[derive(Clone, Copy)]
pub struct SettingsDialog(pub RwSignal<Option<SettingsPage>>);

impl SettingsDialog {
    /// A closed dialog.
    pub fn new() -> Self {
        Self(RwSignal::new(None))
    }

    /// Opens the dialog on `page`, or moves an open one there.
    pub fn open(self, page: SettingsPage) {
        self.0.set(Some(page));
    }

    /// Closes the dialog.
    pub fn close(self) {
        self.0.set(None);
    }
}

impl Default for SettingsDialog {
    fn default() -> Self {
        Self::new()
    }
}

/// The Settings dialog, drawn while the shell's [`SettingsDialog`] is open.
#[component]
pub fn Settings() -> impl IntoView {
    let Some(dialog) = use_context::<SettingsDialog>() else {
        return ().into_any();
    };
    // Open or closed, not which page: a page change keeps the window, and its place.
    let open = Memo::new(move |_| dialog.0.with(Option::is_some));
    view! {
        <Show when=move || open.get()>
            <SettingsWindow dialog=dialog />
        </Show>
    }
    .into_any()
}

/// The open dialog: the page list and the page shown.
#[component]
fn SettingsWindow(dialog: SettingsDialog) -> impl IntoView {
    let close = move || dialog.close();
    let page = move || dialog.0.get().unwrap_or(SettingsPage::General);
    // The Video page's draft, read as the window opens and kept across pages.
    let session = use_context::<SessionContext>();
    let studio = use_context::<Studio>();
    let video = studio.map(VideoDraft::new);
    let drafting =
        move || video.is_some_and(|draft| page() == SettingsPage::Video || draft.dirty());
    // Disposed with this window, so a save that answers after the window closed (and
    // perhaps opened again) closes nothing.
    let alive = StoredValue::new(());
    let save = move || {
        if let (Some(draft), Some(session), Some(studio)) = (video, session, studio) {
            draft.save(session, studio, move || {
                if alive.try_get_value().is_some() {
                    dialog.close();
                }
            });
        }
    };
    let tab_keys = move |event: leptos::ev::KeyboardEvent| {
        let forward = match event.key().as_str() {
            "ArrowDown" => true,
            "ArrowUp" => false,
            _ => return,
        };
        event.prevent_default();
        let next = page().step(forward);
        dialog.open(next);
        focus_tab(next);
    };
    view! {
        <Modal label="Settings" class="settings-dialog" cancel=close>
            <div class="modal-header">
                <div class="modal-titles">
                    <h2 class="modal-title">"Settings"</h2>
                </div>
                <button type="button" class="modal-close" aria-label="Close" on:click=move |_| close()>"×"</button>
            </div>
            <div class="settings-main">
                <nav class="settings-pages" role="tablist" aria-orientation="vertical" aria-label="Settings pages" on:keydown=tab_keys>
                    {SettingsPage::ALL.into_iter().map(|p| {
                        let current = move || page() == p;
                        view! {
                            <button
                                type="button"
                                role="tab"
                                class="settings-page-tab"
                                class:on=current
                                id=format!("settings-tab-{}", p.key())
                                data-page=p.key()
                                aria-selected=move || current().to_string()
                                aria-controls="settings-page"
                                tabindex=move || if current() { "0" } else { "-1" }
                                on:click=move |_| dialog.open(p)
                            >
                                {p.title()}
                            </button>
                        }
                    }).collect_view()}
                </nav>
                <div
                    class="settings-body"
                    id="settings-page"
                    role="tabpanel"
                    aria-labelledby=move || format!("settings-tab-{}", page().key())
                    data-page=move || page().key()
                >
                    <h3 class="settings-page-title">{move || page().title()}</h3>
                    {move || match page() {
                        SettingsPage::General => view! {
                            <LaunchCheckSetting />
                            <crate::agents::AskAgentsSetting />
                            <crate::warm::WarmScenesSetting />
                        }.into_any(),
                        SettingsPage::Video => video
                            .map(|draft| view! { <VideoPage draft=draft /> })
                            .into_any(),
                        SettingsPage::Rendering => view! {
                            <crate::rendering::RenderingSettings />
                        }.into_any(),
                        SettingsPage::Audio => view! {
                            <section class="prop-section">
                                <h4 class="eyebrow">"Audio plugins"</h4>
                                <ClapPlugins />
                            </section>
                        }.into_any(),
                        SettingsPage::Jtunnel => view! {
                            <crate::jtunnel::JtunnelPage />
                        }.into_any(),
                        SettingsPage::Keys => view! {
                            <crate::panels::triggers::KeysAndMidi />
                        }.into_any(),
                        SettingsPage::Plugins => view! { <Plugins /> }.into_any(),
                        SettingsPage::Devices => view! {
                            <NetworkAccessSetting />
                            <crate::jtunnel::JtunnelLink />
                            <crate::ptz_cameras::PtzCameraSettingView />
                            <crate::ptz_controllers::PtzControllerSettingView />
                            <Pairing />
                            <crate::agents::ApprovedAgents />
                        }.into_any(),
                    }}
                </div>
            </div>
            <div class="modal-footer">
                <Show
                    when=drafting
                    fallback=move || view! {
                        <button type="button" class="secondary" data-primary on:click=move |_| close()>"Close"</button>
                    }
                >
                    <button type="button" on:click=move |_| close()>"Cancel"</button>
                    <button
                        type="button"
                        class="primary"
                        data-primary
                        prop:disabled=move || video.is_some_and(|d| d.busy.get())
                        on:click=move |_| save()
                    >
                        "Save"
                    </button>
                </Show>
            </div>
        </Modal>
    }
}

/// Moves the focus to `page`'s tab, as arrow keys in a tab list do.
fn focus_tab(page: SettingsPage) {
    use leptos::wasm_bindgen::JsCast;
    let tab = document()
        .get_element_by_id(&format!("settings-tab-{}", page.key()))
        .and_then(|e| e.dyn_into::<leptos::web_sys::HtmlElement>().ok());
    if let Some(tab) = tab {
        let _ = tab.focus();
    }
}

#[cfg(test)]
mod tests {
    use super::SettingsPage;

    #[test]
    fn the_pages_step_in_order_and_wrap() {
        assert_eq!(SettingsPage::General.step(true), SettingsPage::Video);
        assert_eq!(SettingsPage::Video.step(true), SettingsPage::Rendering);
        assert_eq!(SettingsPage::Rendering.step(true), SettingsPage::Audio);
        assert_eq!(SettingsPage::Audio.step(true), SettingsPage::Jtunnel);
        assert_eq!(SettingsPage::Jtunnel.step(true), SettingsPage::Keys);
        assert_eq!(SettingsPage::Keys.step(true), SettingsPage::Plugins);
        assert_eq!(SettingsPage::Devices.step(true), SettingsPage::General);
        assert_eq!(SettingsPage::General.step(false), SettingsPage::Devices);
        assert_eq!(SettingsPage::Plugins.step(false), SettingsPage::Keys);
    }

    #[test]
    fn each_page_has_its_own_key_and_title() {
        let keys: std::collections::BTreeSet<_> =
            SettingsPage::ALL.iter().map(|p| p.key()).collect();
        assert_eq!(keys.len(), SettingsPage::ALL.len());
        assert_eq!(SettingsPage::Plugins.title(), "Plugins");
        assert_eq!(SettingsPage::Jtunnel.title(), "JTunnel");
    }
}
