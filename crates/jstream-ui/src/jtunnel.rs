//! Settings › JTunnel (`settings.rs`): everything about receiving from JTunnel senders
//! on one page. "Receive from JTunnel senders" and the accepted senders
//! ([ADR-0123](../../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md) decisions 1 and
//! 3) are the desktop app's, so a browser shows only what the receiver is doing.
//!
//! - **Receiving** is the switch, which turns the JTunnel receiver on for this machine.
//!   Off until the person turns it on. Under it, the connection: whether the receiver
//!   runs, the live sender, and whether its audio is arriving ([`arrival`]).
//! - **One live sender.** Any number of senders may be accepted, but JStream receives
//!   from one at a time, so what reads it names no sender ([`bound_input`]). The live one is marked **Live**; each other one stands by with
//!   **Make live**, which switches to it. A sender added or accepted becomes the live
//!   one, replacing the one before, which stays accepted.
//! - **Accepted senders** are listed by tunnel name and the address and port they
//!   send from, each with **Use this sender's state** (ADR-0171 decision 1, on once
//!   the sender is accepted, until the person unticks it: the DAW's transport, tracks and clips become live data that
//!   bindings and sources may read), **Use this sender's MIDI** (ADR-0123 decision 3,
//!   off until the person ticks it: only then do its notes and controls run the
//!   collection's MIDI action bindings, ADR-0207) and Remove. The add row takes a name and an `address:port`; the
//!   app checks the sender as the engine would (a private IPv4 address, a name no other
//!   sender has) and the page shows why it refused one.
//! - **Senders on this network** (protocol 0.114): while the app's receiver runs, the
//!   senders heard on the LAN over mDNS (`jtunnel.senders`), read again on each
//!   `jtunnel.senders_changed`. Each one not on the list has Accept…, which asks first
//!   (ADR-0123 §3: the first use of a sender is explicit), naming the sender and its
//!   address and what accepting lets it do; confirming adds it and makes it live. A
//!   sender already accepted by its name that is now heard at another address (its
//!   DAW restarted on another port) asks the same way, and confirming moves it there.
//!   An accepted one standing by has Make live. A name is the sender's own text, shown
//!   as text. Listing a sender trusts it with nothing.
//! - **In the Mixer** ([ADR-0276](../../../docs/adr/0276-audio-devices-are-sources-and-jtunnel-plays-like-a-device.md)):
//!   the sender's audio is heard through a `network_audio` source, which follows the
//!   live sender. The page names the collection's ones ([`jtunnel_sources`]), and while
//!   there is none it offers **Add JTunnel audio to the Mixer**. Turning receiving on,
//!   or accepting a sender, while receiving is on and the collection has none adds one
//!   ([`add_source_edit`]), so audio that arrives is heard without a trip to Add
//!   Source; deleting it is the person's choice, and it isn't added back until they
//!   turn receiving on or accept a sender again.
//! - **Statistics** (shown in a browser too): the receiver's `network` block of
//!   `profile.get` (0.113), read every two seconds while the page is open. For each
//!   sender it receives from, its sample rate, latency, lead and drift, and its frames
//!   played, concealed, late and repeated and its restarts ([`input_rows`]); then what
//!   the receiver turned away: from outside the LAN, unaccepted, malformed, unsupported,
//!   and the MIDI and state it took or refused ([`receiver_rows`]). The counts run from
//!   when the receiver started. The receive port is one the system picks, so there is
//!   no port to set.
//! - **Saving.** Each change asks the app to save the whole setting
//!   (`host::set_jtunnel`, the app's own command, which no engine client reaches). A
//!   refused change is undone on the page. The app applies a saved change at once,
//!   with no restart, and the senders heard are read again when receiving turns on.
//!
//! Docs: crates/jstream-ui/README.md#design

use crate::app::SessionContext;
use crate::host::{JtunnelSender, JtunnelSetting};
use crate::store::{Collection, Studio};
use jstream_control::Control;
use jstream_control::protocol::{
    Call, CallResult, Edit, JtunnelSenderInfo, NetworkInputProfile, NetworkProfile, Query,
    QueryResult, SourceId, SourceKind,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::time::Duration;

/// How often the page reads the receiver's counts while it is open.
const POLL: Duration = Duration::from_secs(2);

/// The input a reader learned from `input` names: none when `input` is a JTunnel sender
/// this app accepts, since the app receives from one sender at a time and a reader
/// naming no input reads the live one, whatever its tunnel name (ADR-0221); `input`
/// itself for anything else (a MIDI port), or outside the desktop app.
pub fn bound_input(input: &str) -> Option<String> {
    let jtunnel = crate::host::desktop_jtunnel()
        .is_some_and(|setting| setting.accepted.iter().any(|s| s.name == input));
    bound_input_of(input, jtunnel)
}

/// [`bound_input`] once it is known whether `input` is an accepted JTunnel sender.
pub fn bound_input_of(input: &str, jtunnel: bool) -> Option<String> {
    (!jtunnel && !input.is_empty()).then(|| input.to_owned())
}

/// The built-in kind that records a JTunnel sender.
pub const NETWORK_AUDIO: &str = "network_audio";

/// The names of the collection's JTunnel audio sources (`network_audio`), in ID order.
pub fn jtunnel_sources(collection: &Collection) -> Vec<String> {
    collection
        .sources
        .iter()
        .filter(|s| matches!(&s.kind, SourceKind::Builtin { kind } if kind == NETWORK_AUDIO))
        .map(|s| s.name.clone())
        .collect()
}

/// The edit that adds a JTunnel audio source with the ID `source_id`: a
/// `network_audio` source with every setting at its default, so it records the live
/// sender (an empty `sender`, ADR-0221) at the default latency, heard `always` on the
/// master, as a new audio source is.
pub fn add_source_edit(source_id: SourceId) -> Edit {
    Edit::SourceCreate {
        source_id,
        name: "JTunnel audio".into(),
        kind: SourceKind::Builtin {
            kind: NETWORK_AUDIO.into(),
        },
        settings: Default::default(),
        duplicated_from: None,
    }
}

/// Whether a saved setting should bring a JTunnel audio source with it: receiving is on
/// and a sender is accepted, so audio may arrive.
pub fn wants_source(setting: &JtunnelSetting) -> bool {
    setting.on && !setting.accepted.is_empty()
}

/// `jtunnel.senders`: whether the receiver runs, and the senders it heard.
///
/// # Errors
/// The call failed, or the engine answered with something else.
pub async fn heard(control: &dyn Control) -> Result<(bool, Vec<JtunnelSenderInfo>), String> {
    let call = Call::Query {
        query: Query::JtunnelSenders,
    };
    match control.call(call).await {
        Ok(response) => match response.result {
            CallResult::Query {
                result: QueryResult::JtunnelSenders { on, senders },
            } => Ok((on, senders)),
            _ => Err("the engine answered `jtunnel.senders` with something else".into()),
        },
        Err(error) => Err(error.to_string()),
    }
}

/// Whether `setting` accepts the sender `name` at `address`.
pub fn accepts(setting: &JtunnelSetting, name: &str, address: &str) -> bool {
    setting
        .accepted
        .iter()
        .any(|sender| sender.name == name && sender.address == address)
}

/// The setting with one more sender, or why the page won't ask the app to add it. The
/// app checks the address itself; this only catches what is plainly missing.
pub fn with_sender(
    setting: &JtunnelSetting,
    name: &str,
    address: &str,
) -> Result<JtunnelSetting, &'static str> {
    let name = name.trim();
    let address = address.trim();
    if name.is_empty() {
        return Err("Type the sender's tunnel name.");
    }
    if address.is_empty() {
        return Err("Type the address and port it sends from, such as 192.168.1.5:9000.");
    }
    if setting.accepted.iter().any(|sender| sender.name == name) {
        return Err("A sender with that name is already accepted.");
    }
    let mut next = setting.clone();
    next.accepted.push(JtunnelSender {
        name: name.to_owned(),
        address: address.to_owned(),
        state: true,
        midi: false,
    });
    next.live = Some(name.to_owned());
    Ok(next)
}

/// The setting with a sender heard on the LAN accepted and live: added, or, when a
/// sender of that name is accepted at another address, moved there with its "Use this
/// sender's state" kept.
pub fn with_heard(
    setting: &JtunnelSetting,
    name: &str,
    address: &str,
) -> Result<JtunnelSetting, &'static str> {
    let Some(at) = setting
        .accepted
        .iter()
        .position(|sender| sender.name == name)
    else {
        return with_sender(setting, name, address);
    };
    let mut next = setting.clone();
    address.trim().clone_into(&mut next.accepted[at].address);
    next.live = Some(name.to_owned());
    Ok(next)
}

/// The setting with `name` the live sender.
pub fn with_live(setting: &JtunnelSetting, name: &str) -> JtunnelSetting {
    let mut next = setting.clone();
    next.live = Some(name.to_owned());
    next
}

/// The receiver's last two readings of `profile.get`'s `network` block, so the page can
/// tell whether a sender's audio is still arriving.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readings {
    /// Whether the engine has answered once.
    pub read: bool,
    /// The reading before the last.
    pub before: Option<NetworkProfile>,
    /// The last reading: `None` while the receiver is off.
    pub now: Option<NetworkProfile>,
    /// Why the last reading failed.
    pub problem: Option<String>,
}

impl Readings {
    /// The readings with `next` the newest.
    pub fn push(&mut self, next: Result<Option<NetworkProfile>, String>) {
        match next {
            Ok(network) => {
                self.before = self.now.take();
                self.now = network;
                self.problem = None;
            }
            Err(why) => self.problem = Some(why),
        }
        self.read = true;
    }
}

/// What a sender's stream is doing, from the receiver's last two readings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    /// The receiver is off.
    Off,
    /// The receiver doesn't receive from this sender: it stands by.
    StandingBy,
    /// Nothing has arrived from it since the receiver started.
    Waiting,
    /// Its audio is arriving.
    Receiving,
    /// Audio came from it before, but none since the last reading.
    Quiet,
}

impl Arrival {
    /// The words the page shows for it.
    pub fn label(self) -> &'static str {
        match self {
            Arrival::Off => "Receiver off",
            Arrival::StandingBy => "Standing by",
            Arrival::Waiting => "Waiting for audio",
            Arrival::Receiving => "Receiving",
            Arrival::Quiet => "No audio arriving",
        }
    }

    /// A stable key for styles and tests.
    pub fn key(self) -> &'static str {
        match self {
            Arrival::Off => "off",
            Arrival::StandingBy => "standing-by",
            Arrival::Waiting => "waiting",
            Arrival::Receiving => "receiving",
            Arrival::Quiet => "quiet",
        }
    }
}

/// What `sender`'s stream is doing: receiving while its played frames grew since the
/// reading before, quiet once they stop. Fewer than before means the receiver started
/// again, so its count did too: that is a fresh start, and counts as receiving.
pub fn arrival(readings: &Readings, sender: &str) -> Arrival {
    let Some(now) = &readings.now else {
        return Arrival::Off;
    };
    let find = |network: &NetworkProfile| {
        network
            .inputs
            .iter()
            .find(|input| input.sender == sender)
            .map(|input| input.played)
    };
    let Some(played) = find(now) else {
        return Arrival::StandingBy;
    };
    match readings.before.as_ref().and_then(find) {
        _ if played == 0 => Arrival::Waiting,
        // Fewer than before: the receiver started again, and its count with it.
        Some(earlier) if played == earlier => Arrival::Quiet,
        _ => Arrival::Receiving,
    }
}

/// One sender's numbers as the page lists them, each a label and its value.
pub fn input_rows(input: &NetworkInputProfile) -> Vec<(&'static str, String)> {
    let ms = |value: jstream_control::protocol::Finite32| format!("{:.1} ms", f32::from(value));
    vec![
        (
            "Sample rate",
            if input.sample_rate == 0 {
                "—".to_owned()
            } else {
                format!("{} Hz", input.sample_rate)
            },
        ),
        ("Latency", ms(input.latency_ms)),
        ("Lead", ms(input.lead_ms)),
        (
            "Clock drift",
            input.drift_ppm.map_or_else(
                || "—".to_owned(),
                |ppm| format!("{:+.1} ppm", f32::from(ppm)),
            ),
        ),
        ("Played", input.played.to_string()),
        ("Concealed", input.concealed.to_string()),
        ("Late", input.late.to_string()),
        ("Repeats", input.repeats.to_string()),
        ("Restarts", input.restarts.to_string()),
        (
            "Recorded by a source",
            if input.recording { "Yes" } else { "No" }.to_owned(),
        ),
    ]
}

/// What the receiver took and turned away, each a label and its count.
pub fn receiver_rows(network: &NetworkProfile) -> Vec<(&'static str, u64)> {
    vec![
        ("MIDI messages", network.midi),
        ("State messages", network.state),
        ("State with its use off", network.state_off),
        ("State dropped", network.state_dropped),
        ("From outside the LAN", network.outside_lan),
        ("From an unaccepted address", network.unaccepted),
        ("Malformed", network.malformed),
        ("Unsupported audio", network.unsupported),
    ]
}

/// `profile.get`'s `network` block: `None` while the receiver is off.
///
/// # Errors
/// The call failed, or the engine answered with something else.
pub async fn network(control: &dyn Control) -> Result<Option<NetworkProfile>, String> {
    let call = Call::Query {
        query: Query::ProfileGet {
            seconds: Some(1),
            top: Some(1),
        },
    };
    match control.call(call).await {
        Ok(response) => match response.result {
            CallResult::Query {
                result: QueryResult::ProfileGet { profile },
            } => Ok(profile.network),
            _ => Err("the engine answered `profile.get` with something else".into()),
        },
        Err(error) => Err(error.to_string()),
    }
}

/// Settings › JTunnel: the setting where the desktop app has it, then the receiver's
/// connection and counts, read every two seconds while the page is open.
#[component]
pub fn JtunnelPage() -> impl IntoView {
    let readings = RwSignal::new(Readings::default());
    if let Some(session) = use_context::<SessionContext>() {
        let read = move || {
            let Some(current) = session.get() else {
                return;
            };
            spawn_local(async move {
                let next = network(&*current.control).await;
                readings.try_update(|now| now.push(next));
            });
        };
        read();
        if let Ok(timer) = set_interval_with_handle(read, POLL) {
            on_cleanup(move || timer.clear());
        }
    }
    let desktop = crate::host::desktop_jtunnel().is_some();
    view! {
        {(!desktop).then(|| view! {
            <p class="settings-check-note jtunnel-elsewhere">
                "Which JTunnel senders JStream receives from is set in the JStream app, on the machine the engine runs on. What the receiver is doing shows below."
            </p>
        })}
        <JtunnelSettingView readings=readings />
        <JtunnelStats readings=readings />
    }
}

/// A row on another page that opens Settings › JTunnel, where JTunnel's settings were
/// before they had a page of their own. Shows nothing outside the desktop app.
#[component]
pub fn JtunnelLink() -> impl IntoView {
    let (Some(_), Some(dialog)) = (
        crate::host::desktop_jtunnel(),
        use_context::<crate::settings::SettingsDialog>(),
    ) else {
        return ().into_any();
    };
    view! {
        <section class="prop-section jtunnel-link">
            <h4 class="eyebrow">"JTunnel"</h4>
            <p class="settings-check-note">
                "The JTunnel senders JStream receives from, and what each is sending, are on the JTunnel page."
            </p>
            <button type="button" on:click=move |_| dialog.open(crate::settings::SettingsPage::Jtunnel)>
                "JTunnel settings…"
            </button>
        </section>
    }
    .into_any()
}

/// The receiver's counts: each sender it receives from, then what it turned away.
#[component]
fn JtunnelStats(readings: RwSignal<Readings>) -> impl IntoView {
    let body = move || {
        readings.with(|r| {
            if !r.read {
                return view! { <p class="placeholder">"Reading the receiver…"</p> }.into_any();
            }
            let problem = r
                .problem
                .clone()
                .map(|why| view! { <p class="problem" role="alert">{why}</p> });
            let Some(network) = r.now.clone() else {
                return view! {
                    {problem}
                    <p class="placeholder">"The receiver is off, so there is nothing to count."</p>
                }
                .into_any();
            };
            let inputs = if network.inputs.is_empty() {
                view! { <p class="placeholder">"The receiver has no live sender."</p> }.into_any()
            } else {
                network
                    .inputs
                    .iter()
                    .map(|input| {
                        let state = arrival(r, &input.sender);
                        view! {
                            <div class="jtunnel-input" data-sender=input.sender.clone()>
                                <div class="jtunnel-input-head">
                                    <span class="device-name">{input.sender.clone()}</span>
                                    <span class="jtunnel-arrival" data-arrival=state.key()>{state.label()}</span>
                                </div>
                                <dl class="jtunnel-stats">
                                    {input_rows(input).into_iter().map(|(label, value)| view! {
                                        <dt>{label}</dt>
                                        <dd>{value}</dd>
                                    }).collect_view()}
                                </dl>
                            </div>
                        }
                    })
                    .collect_view()
                    .into_any()
            };
            view! {
                {problem}
                {inputs}
                <h4 class="jtunnel-heard-title">"Receiver"</h4>
                <dl class="jtunnel-stats jtunnel-receiver">
                    {receiver_rows(&network).into_iter().map(|(label, value)| view! {
                        <dt>{label}</dt>
                        <dd>{value}</dd>
                    }).collect_view()}
                </dl>
                <p class="settings-check-note">"Counted since the receiver started."</p>
            }
            .into_any()
        })
    };
    view! {
        <section class="prop-section jtunnel-statistics">
            <h4 class="eyebrow">"Statistics"</h4>
            {body}
        </section>
    }
}

/// The switch and the accepted senders. Shows nothing outside the desktop app.
#[component]
pub fn JtunnelSettingView(
    /// The receiver's readings, for the connection line and each sender's state.
    readings: RwSignal<Readings>,
) -> impl IntoView {
    let Some(started) = crate::host::desktop_jtunnel() else {
        return ().into_any();
    };
    let setting = RwSignal::new(started);
    let problem = RwSignal::new(None::<String>);
    let name = RwSignal::new(String::new());
    let address = RwSignal::new(String::new());
    let session = use_context::<SessionContext>();
    let studio = use_context::<Studio>();
    // The collection's JTunnel audio sources, by name; `None` before it is read.
    let sources = move || {
        studio.and_then(|studio| studio.collection.with(|c| c.as_ref().map(jtunnel_sources)))
    };
    // Adds a JTunnel audio source unless the collection has one.
    let add_source = move || {
        let (Some(session), Some(studio)) = (session, studio) else {
            return;
        };
        let Some(open) = session.get() else {
            return;
        };
        let has = studio
            .collection
            .with_untracked(|c| c.as_ref().map(|c| !jtunnel_sources(c).is_empty()));
        if has != Some(false) {
            return;
        }
        let edit = add_source_edit(SourceId::new(studio.fresh_id(&open, "jtunnel")));
        spawn_local(async move {
            if let Err(error) = crate::store::apply(&open, vec![edit], None).await {
                problem.try_set(Some(format!(
                    "The JTunnel audio source could not be added: {error}"
                )));
            }
        });
    };
    let save = move |next: JtunnelSetting, added: bool| {
        let before = setting.get_untracked();
        let brings = wants_source(&next) && !wants_source(&before)
            || wants_source(&next) && next.accepted.len() > before.accepted.len();
        setting.set(next.clone());
        spawn_local(async move {
            match crate::host::set_jtunnel(&next).await {
                None => {
                    problem.try_set(None);
                    if brings {
                        add_source();
                    }
                    if added {
                        name.try_set(String::new());
                        address.try_set(String::new());
                    }
                }
                Some(why) => {
                    setting.try_set(before);
                    problem.try_set(Some(why));
                }
            }
        });
    };
    let toggle = move |on: bool| {
        let mut next = setting.get_untracked();
        next.on = on;
        save(next, false);
    };
    let remove = move |gone: String| {
        let mut next = setting.get_untracked();
        next.accepted.retain(|sender| sender.name != gone);
        if next.live.as_deref() == Some(gone.as_str()) {
            // The first one left takes over.
            next.live = None;
        }
        save(next, false);
    };
    let make_live = move |name: String| save(with_live(&setting.get_untracked(), &name), false);
    let use_state = move |name: String, on: bool| {
        let mut next = setting.get_untracked();
        for sender in &mut next.accepted {
            if sender.name == name {
                sender.state = on;
            }
        }
        save(next, false);
    };
    let use_midi = move |name: String, on: bool| {
        let mut next = setting.get_untracked();
        for sender in &mut next.accepted {
            if sender.name == name {
                sender.midi = on;
            }
        }
        save(next, false);
    };
    let add = move || match with_sender(
        &setting.get_untracked(),
        &name.get_untracked(),
        &address.get_untracked(),
    ) {
        Ok(next) => save(next, true),
        Err(why) => {
            problem.set(Some(why.to_owned()));
        }
    };
    // The senders heard on the LAN, read when the page opens and on each change.
    let listed = RwSignal::new(None::<(bool, Vec<JtunnelSenderInfo>)>);
    let pending = RwSignal::new(None::<(String, String)>);
    if let (Some(session), Some(studio)) =
        (use_context::<SessionContext>(), use_context::<Studio>())
    {
        Effect::new(move |_| {
            studio.jtunnel_changed.track();
            let Some(current) = session.get() else {
                return;
            };
            spawn_local(async move {
                match heard(&*current.control).await {
                    Ok(now) => {
                        listed.try_set(Some(now));
                    }
                    Err(why) => {
                        problem.try_set(Some(why));
                    }
                }
            });
        });
    }
    let accept = move |name: String, address: String| {
        pending.set(None);
        match with_heard(&setting.get_untracked(), &name, &address) {
            Ok(next) => save(next, false),
            Err(why) => problem.set(Some(why.to_owned())),
        }
    };
    let heard_view = move || {
        let (on, senders) = listed.get()?;
        if !on {
            return Some(
                view! {
                    <p class="settings-check-note">
                        "Senders on this network show here while receiving is on."
                    </p>
                }
                .into_any(),
            );
        }
        if senders.is_empty() {
            return Some(
                view! { <p class="placeholder">"No JTunnel sender has answered on this network."</p> }
                    .into_any(),
            );
        }
        Some(
            view! {
                <ul class="device-list">
                    {senders.into_iter().map(|sender| {
                        let name = sender.remote_name.clone();
                        let address = sender.address.clone();
                        let ask = (name.clone(), address.clone());
                        let shown = (name.clone(), address.clone());
                        view! {
                            <li class="device">
                                <span class="device-name">{name}</span>
                                <span class="device-dates">{address}</span>
                                {move || {
                                    let (name, address) = shown.clone();
                                    let (known, live) = setting.with(|now| {
                                        (accepts(now, &name, &address), now.live_name() == Some(name.as_str()))
                                    });
                                    if known && live {
                                        view! { <span class="jtunnel-live">"Live"</span> }.into_any()
                                    } else if known {
                                        view! {
                                            <button type="button" on:click=move |_| make_live(name.clone())>
                                                "Make live"
                                            </button>
                                        }
                                        .into_any()
                                    } else {
                                        let ask = ask.clone();
                                        view! {
                                            <button type="button" on:click=move |_| pending.set(Some(ask.clone()))>
                                                "Accept…"
                                            </button>
                                        }
                                        .into_any()
                                    }
                                }}
                            </li>
                        }
                    }).collect_view()}
                </ul>
            }
            .into_any(),
        )
    };
    let confirm_view = move || {
        let (name, address) = pending.get()?;
        let (n, a) = (name.clone(), address.clone());
        let replaces = setting.with(|now| {
            let moved = now
                .accepted
                .iter()
                .find(|sender| sender.name == name)
                .map(|sender| sender.address.clone());
            let live = now
                .live_name()
                .filter(|live| *live != name)
                .map(str::to_owned);
            match (moved, live) {
                (Some(before), _) => {
                    format!(" It moves from {before}, and becomes the live sender.")
                }
                (None, Some(live)) => {
                    format!(" It becomes the live sender in place of {live}, which stays accepted.")
                }
                (None, None) => " It becomes the live sender.".to_owned(),
            }
        });
        Some(view! {
            <div class="jtunnel-confirm" role="alertdialog" aria-label="Accept this sender?">
                <p>
                    "Accept the JTunnel sender "<strong>{name}</strong>" at "<code>{address}</code>
                    "? Its audio can then feed a network audio source that names it, and its MIDI the MIDI sources. Only accept a sender you know is yours: anyone on this network can announce a name."
                    {replaces}
                </p>
                <button type="button" class="primary" on:click=move |_| accept(n.clone(), a.clone())>"Accept"</button>
                <button type="button" on:click=move |_| pending.set(None)>"Cancel"</button>
            </div>
        })
    };
    // The connection, as the page's first lines read it.
    let connection = move || {
        let (on, live) = setting.with(|now| (now.on, now.live_name().map(str::to_owned)));
        let state = readings.with(|r| r.read.then(|| live.as_deref().map(|name| arrival(r, name))));
        let text = match (on, live.as_deref(), state) {
            (false, _, _) => "Not receiving: the switch is off.".to_owned(),
            (true, None, _) => {
                "Receiving is on, with no sender accepted. Accept one below.".to_owned()
            }
            (true, Some(name), Some(Some(state))) => {
                format!("Live sender: {name}. {}.", state.label())
            }
            (true, Some(name), _) => format!("Live sender: {name}."),
        };
        let key = state.flatten().map_or("off", Arrival::key);
        view! { <p class="jtunnel-connection" data-arrival=key role="status">{text}</p> }
    };
    view! {
        <section class="prop-section jtunnel-setting">
            <h4 class="eyebrow">"Receiving"</h4>
            <label class="settings-check">
                <input
                    type="checkbox"
                    aria-label="Receive from JTunnel senders"
                    prop:checked=move || setting.with(|now| now.on)
                    on:change=move |event| toggle(event_target_checked(&event))
                />
                <span>
                    <span class="settings-check-label">"Receive from JTunnel senders"</span>
                    <span class="settings-check-note">
                        "When on, JStream takes audio and MIDI from the live JTunnel sender below, over UDP on this network, and the DAW's state from it unless you untick it. You can accept several senders, but only one is live at a time; the others stand by. Only the senders you accept here get in, each from the address and port it sends from. Off until you turn it on."
                    </span>
                </span>
            </label>
            {connection}
            <div class="jtunnel-mixer" role="status">
                {move || match sources() {
                    None => ().into_any(),
                    Some(names) if names.is_empty() => view! {
                        <p class="settings-check-note">
                            "No source plays JTunnel audio yet, so what a sender sends isn't heard."
                        </p>
                        <button type="button" on:click=move |_| add_source()>
                            "Add JTunnel audio to the Mixer"
                        </button>
                    }
                    .into_any(),
                    Some(names) => view! {
                        <p class="settings-check-note">
                            {format!("Heard in the Mixer through {}.", names.join(", "))}
                        </p>
                    }
                    .into_any(),
                }}
            </div>
        </section>
        <section class="prop-section jtunnel-setting" id="jtunnel-accepted">
            <h4 class="eyebrow">"Accepted senders"</h4>
            {move || {
                let list = setting.with(|now| now.accepted.clone());
                if list.is_empty() {
                    return view! { <p class="placeholder">"No sender is accepted."</p> }.into_any();
                }
                view! {
                    <ul class="device-list">
                        {list.into_iter().map(|sender| {
                            let gone = sender.name.clone();
                            let named = sender.name.clone();
                            let midi_named = sender.name.clone();
                            let midi_label = format!("Use the MIDI of {}", sender.name);
                            let picked = sender.name.clone();
                            let watched = sender.name.clone();
                            let label = format!("Use the state of {}", sender.name);
                            let live = setting.with(|now| now.live_name() == Some(sender.name.as_str()));
                            let state = move || {
                                let on = setting.with(|now| now.on);
                                readings.with(|r| {
                                    (live && on && r.read).then(|| {
                                        let state = arrival(r, &watched);
                                        view! { <span class="jtunnel-arrival" data-arrival=state.key()>{state.label()}</span> }
                                    })
                                })
                            };
                            view! {
                                <li class="device" class:jtunnel-is-live=live>
                                    <span class="device-name">{sender.name}</span>
                                    <span class="device-dates">{sender.address}</span>
                                    {if live {
                                        view! { <span class="jtunnel-live">"Live"</span> }.into_any()
                                    } else {
                                        view! {
                                            <button type="button" title="Receive from this sender instead of the live one" on:click=move |_| make_live(picked.clone())>
                                                "Make live"
                                            </button>
                                        }
                                        .into_any()
                                    }}
                                    {state}
                                    <label class="jtunnel-state" title="Take the DAW's state from this sender (its transport, tracks and clips), for bindings and sources to read. On once the sender is accepted.">
                                        <input
                                            type="checkbox"
                                            aria-label=label
                                            prop:checked=sender.state
                                            on:change=move |event| use_state(named.clone(), event_target_checked(&event))
                                        />
                                        "Use this sender's state"
                                    </label>
                                    <label class="jtunnel-state" title="Let this sender's notes and controls run the collection's MIDI triggers, such as a pad bound to push to talk. Off until you turn it on; its MIDI is drawn either way.">
                                        <input
                                            type="checkbox"
                                            aria-label=midi_label
                                            prop:checked=sender.midi
                                            on:change=move |event| use_midi(midi_named.clone(), event_target_checked(&event))
                                        />
                                        "Use this sender's MIDI"
                                    </label>
                                    <button type="button" on:click=move |_| remove(gone.clone())>"Remove"</button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                }
                .into_any()
            }}
            <form class="jtunnel-add" on:submit=move |event| { event.prevent_default(); add(); }>
                <input
                    type="text"
                    aria-label="Sender name"
                    placeholder="Name"
                    prop:value=move || name.get()
                    on:input=move |event| name.set(event_target_value(&event))
                />
                <input
                    type="text"
                    aria-label="Sender address and port"
                    placeholder="192.168.1.5:9000"
                    prop:value=move || address.get()
                    on:input=move |event| address.set(event_target_value(&event))
                />
                <button type="submit">"Add sender"</button>
            </form>
            {move || problem.get().map(|why| view! { <p class="problem" role="alert">{why}</p> })}
        </section>
        <section class="prop-section jtunnel-setting">
            <h4 class="eyebrow">"Senders on this network"</h4>
            {heard_view}
            {confirm_view}
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::{NETWORK_AUDIO, add_source_edit, wants_source, with_sender};
    use crate::host::{JtunnelSender, JtunnelSetting};
    use jstream_control::protocol::{Edit, SourceId, SourceKind};

    fn sender(name: &str, address: &str, state: bool) -> JtunnelSender {
        JtunnelSender {
            name: name.to_owned(),
            address: address.to_owned(),
            state,
            midi: false,
        }
    }

    /// Audio that may arrive brings a source to hear it through: receiving on with a
    /// sender accepted. The source follows the live sender with every setting at its
    /// default.
    #[test]
    fn receiving_from_a_sender_wants_a_jtunnel_audio_source() {
        let mut setting = JtunnelSetting::default();
        assert!(!wants_source(&setting));
        setting
            .accepted
            .push(sender("daw", "192.168.1.20:5004", true));
        assert!(!wants_source(&setting), "receiving is off");
        setting.on = true;
        assert!(wants_source(&setting));
        setting.accepted.clear();
        assert!(!wants_source(&setting), "no sender is accepted");
        let edit = add_source_edit(SourceId::new("jtunnel-1"));
        assert!(matches!(
            edit,
            Edit::SourceCreate { ref source_id, ref kind, ref settings, .. }
                if source_id.as_str() == "jtunnel-1"
                    && *kind == SourceKind::Builtin { kind: NETWORK_AUDIO.into() }
                    && settings.is_empty()
        ));
    }

    #[test]
    fn the_setting_reads_and_writes_the_apps_json() {
        let text = r#"{"on":true,"accepted":[{"name":"Bitwig","address":"192.168.1.5:9000"},{"name":"Live","address":"10.0.0.2:9000","state":false},{"name":"Pads","address":"10.0.0.3:9000","midi":true},{"name":7}]}"#;
        let setting = JtunnelSetting::parse(text);
        assert!(setting.on);
        assert_eq!(
            setting.accepted,
            vec![
                sender("Bitwig", "192.168.1.5:9000", true),
                sender("Live", "10.0.0.2:9000", false),
                JtunnelSender {
                    midi: true,
                    ..sender("Pads", "10.0.0.3:9000", true)
                },
            ],
            "an entry it can't read is left out, state is on unless it says off, and MIDI \
             off unless it says on"
        );
        assert_eq!(JtunnelSetting::parse(&setting.to_json()), setting);
        assert_eq!(JtunnelSetting::parse("not json"), JtunnelSetting::default());
        assert!(!JtunnelSetting::parse(r#"{"on":"yes"}"#).on);
    }

    #[test]
    fn a_heard_sender_is_accepted_only_by_its_name_at_its_address() {
        let one =
            with_sender(&JtunnelSetting::default(), "Bitwig", "192.168.1.5:9000").expect("added");
        assert!(super::accepts(&one, "Bitwig", "192.168.1.5:9000"));
        assert!(!super::accepts(&one, "Bitwig", "192.168.1.6:9000"));
        assert!(!super::accepts(&one, "bitwig", "192.168.1.5:9000"));
    }

    #[test]
    fn a_sender_needs_a_name_an_address_and_a_name_of_its_own() {
        let none = JtunnelSetting::default();
        let one = with_sender(&none, " Bitwig ", " 192.168.1.5:9000 ").expect("added");
        assert_eq!(
            one.accepted,
            vec![sender("Bitwig", "192.168.1.5:9000", true)],
            "a new sender's state is on"
        );
        assert!(with_sender(&none, "  ", "192.168.1.5:9000").is_err());
        assert!(with_sender(&none, "Bitwig", "").is_err());
        assert!(with_sender(&one, "Bitwig", "192.168.1.6:9000").is_err());
    }

    /// One live sender: an added or accepted one becomes live, a sender heard at a new
    /// address moves there, and with none named the first is live.
    #[test]
    fn one_sender_is_live_and_a_moved_one_follows_its_new_address() {
        let one =
            with_sender(&JtunnelSetting::default(), "Bitwig", "192.168.1.57:47000").expect("added");
        assert_eq!(one.live_name(), Some("Bitwig"));
        let two = super::with_heard(&one, "Live", "192.168.1.58:47000").expect("accepted");
        assert_eq!(two.live_name(), Some("Live"), "the accepted one goes live");
        assert_eq!(two.accepted.len(), 2, "the one before stays accepted");
        let back = super::with_live(&two, "Bitwig");
        assert_eq!(back.live_name(), Some("Bitwig"));
        let mut off = two.clone();
        off.accepted[1].state = false;
        let moved = super::with_heard(&off, "Live", "192.168.1.58:47001").expect("moved");
        assert_eq!(moved.accepted.len(), 2);
        assert_eq!(moved.accepted[1].address, "192.168.1.58:47001");
        assert!(!moved.accepted[1].state, "its state switch is kept");
        let unnamed = JtunnelSetting {
            live: None,
            ..two.clone()
        };
        assert_eq!(unnamed.live_name(), Some("Bitwig"));
        let gone = JtunnelSetting {
            live: Some("Removed".into()),
            ..two
        };
        assert_eq!(gone.live_name(), Some("Bitwig"));
        assert_eq!(JtunnelSetting::parse(&moved.to_json()), moved);
    }

    /// ADR-0221: a reader learned from an accepted JTunnel sender names no input, so it
    /// follows whichever sender is live; a MIDI port keeps its name.
    #[test]
    fn a_reader_learned_from_a_jtunnel_sender_names_no_input() {
        assert_eq!(super::bound_input_of("Bitwig", true), None);
        assert_eq!(
            super::bound_input_of("Pads", false),
            Some("Pads".to_owned())
        );
        assert_eq!(super::bound_input_of("", false), None);
    }

    fn input(sender: &str, played: u64) -> jstream_control::protocol::NetworkInputProfile {
        jstream_control::protocol::NetworkInputProfile {
            sender: sender.to_owned(),
            sample_rate: if played == 0 { 0 } else { 48_000 },
            played,
            ..Default::default()
        }
    }

    fn reading(
        inputs: Vec<jstream_control::protocol::NetworkInputProfile>,
    ) -> jstream_control::protocol::NetworkProfile {
        jstream_control::protocol::NetworkProfile {
            inputs,
            ..Default::default()
        }
    }

    /// A sender is receiving while its played frames grow, quiet once they stop, waiting
    /// before any arrive, standing by when the receiver doesn't take it, and every
    /// sender is off while the receiver is.
    #[test]
    fn a_senders_arrival_follows_its_played_frames() {
        use super::{Arrival, Readings, arrival};
        let mut readings = Readings::default();
        readings.push(Ok(None));
        assert_eq!(arrival(&readings, "Bitwig"), Arrival::Off);
        readings.push(Ok(Some(reading(vec![input("Bitwig", 0)]))));
        assert_eq!(arrival(&readings, "Bitwig"), Arrival::Waiting);
        assert_eq!(arrival(&readings, "Live"), Arrival::StandingBy);
        readings.push(Ok(Some(reading(vec![input("Bitwig", 100)]))));
        assert_eq!(arrival(&readings, "Bitwig"), Arrival::Receiving);
        readings.push(Ok(Some(reading(vec![input("Bitwig", 100)]))));
        assert_eq!(arrival(&readings, "Bitwig"), Arrival::Quiet);
        readings.push(Ok(Some(reading(vec![input("Bitwig", 40)]))));
        assert_eq!(
            arrival(&readings, "Bitwig"),
            Arrival::Receiving,
            "a count that went down is a receiver that started again"
        );
        readings.push(Ok(Some(reading(vec![input("Bitwig", 40)]))));
        readings.push(Err("gone".into()));
        assert_eq!(readings.problem.as_deref(), Some("gone"));
        assert_eq!(
            arrival(&readings, "Bitwig"),
            Arrival::Quiet,
            "a failed reading keeps the last one"
        );
    }

    #[test]
    fn the_counts_are_listed_with_their_labels() {
        let mut one = input("Bitwig", 10);
        one.concealed = 2;
        one.late = 3;
        one.restarts = 1;
        let rows = super::input_rows(&one);
        let value = |label: &str| {
            rows.iter()
                .find(|(l, _)| *l == label)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(value("Sample rate"), "48000 Hz");
        assert_eq!(value("Concealed"), "2");
        assert_eq!(value("Late"), "3");
        assert_eq!(value("Restarts"), "1");
        assert_eq!(
            value("Clock drift"),
            "—",
            "no drift before enough has arrived"
        );
        let network = jstream_control::protocol::NetworkProfile {
            malformed: 4,
            unsupported: 5,
            ..Default::default()
        };
        let rows = super::receiver_rows(&network);
        assert!(rows.contains(&("Malformed", 4)));
        assert!(rows.contains(&("Unsupported audio", 5)));
    }
}
