//! The Stream stats panel (ST-01, spec-panels.md 6): one output's live stats from
//! `stats.tick`'s `outputs` (protocol 0.57). The status line has the LIVE or READY pill,
//! the output and its uptime; under it the bitrate and the dropped frames, the health the
//! engine works out, a two-minute bitrate chart kept here with a hover readout of one
//! reading, and the output's details.
//!
//! The panel shows the output the person picks, or else the first running stream, the
//! first running output, then the first stream. What only YouTube knows (watching,
//! likes, chat, YouTube's own health) needs a sign-in this build doesn't have, so those
//! tiles aren't shown.
//!
//! Docs: crates/jstream-ui/README.md#design, docs/UI-FEATURES.md#live-panels

use crate::app::SessionContext;
use crate::icons::Icon;
use crate::panels::outputs::{OutputRow, describe_row, is_running, load, target_summary};
use futures_util::StreamExt;
use jstream_control::protocol::{
    AudioCodec, EncoderProfile, EncoderProfileId, EncoderProfileInfo, Event, OutputHealth,
    OutputId, OutputKind, OutputState, OutputStatsInfo, RateControl, VideoCodec,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos::wasm_bindgen::JsCast;
use std::collections::{BTreeMap, VecDeque};

/// How many samples the chart keeps: two minutes of ticks, about one a second.
pub const CHART_SAMPLES: usize = 120;

/// The chart's drawing box, as the prototype's: 240×64 user units.
const CHART_W: f64 = 240.0;
const CHART_H: f64 = 64.0;

/// What the panel keeps from the ticks: each running output's latest stats and its
/// bitrate over the last [`CHART_SAMPLES`] ticks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readings {
    /// The latest stats of each output the last tick listed.
    pub latest: BTreeMap<OutputId, OutputStatsInfo>,
    /// Each listed output's `kbps`, oldest first.
    pub history: BTreeMap<OutputId, VecDeque<u32>>,
}

impl Readings {
    /// Takes one tick's `outputs`. An output the tick leaves out has stopped, and its
    /// history goes; one whose uptime went down was started again, and its history
    /// starts over.
    pub fn observe(&mut self, outputs: &[OutputStatsInfo]) {
        let listed: Vec<&OutputId> = outputs.iter().map(|o| &o.output_id).collect();
        self.latest.retain(|id, _| listed.contains(&id));
        self.history.retain(|id, _| listed.contains(&id));
        for output in outputs {
            let restarted = self
                .latest
                .get(&output.output_id)
                .is_some_and(|before| output.uptime_ms < before.uptime_ms);
            let history = self.history.entry(output.output_id.clone()).or_default();
            if restarted {
                history.clear();
            }
            history.push_back(output.kbps);
            while history.len() > CHART_SAMPLES {
                history.pop_front();
            }
            self.latest.insert(output.output_id.clone(), output.clone());
        }
    }
}

/// The output the panel shows: `picked` while it exists; else the first running
/// stream, the first running output, the first stream, then the first output.
pub fn shown_output(rows: &[OutputRow], picked: Option<&OutputId>) -> Option<OutputId> {
    if let Some(picked) = picked
        && rows.iter().any(|row| &row.info.output_id == picked)
    {
        return Some(picked.clone());
    }
    let stream = |row: &&OutputRow| matches!(row.info.kind, OutputKind::Rtmp { .. });
    let running = |row: &&OutputRow| is_running(row.state);
    rows.iter()
        .filter(stream)
        .find(running)
        .or_else(|| rows.iter().find(running))
        .or_else(|| rows.iter().find(stream))
        .or_else(|| rows.first())
        .map(|row| row.info.output_id.clone())
}

/// Whether the pill says LIVE: the output runs and is past starting.
pub fn is_live(state: OutputState) -> bool {
    matches!(state, OutputState::Active | OutputState::Reconnecting)
}

/// An uptime as HH:MM:SS, or `--:--:--` when not live.
pub fn uptime(ms: Option<u64>) -> String {
    let Some(ms) = ms else {
        return "--:--:--".into();
    };
    let secs = ms / 1000;
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// A bitrate in Mbps with two decimals, as the prototype shows it.
pub fn mbps(kbps: u32) -> String {
    format!("{:.2} Mbps", f64::from(kbps) / 1000.0)
}

/// The dropped-frames tile's sub line: the share of this run's video frames lost.
pub fn dropped_share(stats: &OutputStatsInfo) -> String {
    let total = stats.frames.saturating_add(stats.dropped_frames);
    let share = if total == 0 {
        0.0
    } else {
        stats.dropped_frames as f64 * 100.0 / total as f64
    };
    format!("{share:.2}% this run")
}

/// The health card's label, note and style class.
pub fn health_text(health: Option<OutputHealth>) -> (&'static str, &'static str, &'static str) {
    match health {
        None => ("Waiting", "The output isn't running.", "waiting"),
        Some(OutputHealth::Waiting) => (
            "Waiting",
            "The output hasn't sent any video yet.",
            "waiting",
        ),
        Some(OutputHealth::Good) => (
            "Excellent",
            "Nothing dropped in the last 10 seconds.",
            "good",
        ),
        Some(OutputHealth::Fair) => (
            "OK",
            "A few frames or packets were dropped in the last 10 seconds.",
            "fair",
        ),
        Some(OutputHealth::Poor) => (
            "Poor",
            "The connection is down and reconnecting, or 2% or more of the frames were dropped in the last 10 seconds.",
            "poor",
        ),
        Some(_) => (
            "Unknown",
            "The engine reports a health this page doesn't know.",
            "waiting",
        ),
    }
}

/// The profile an output uses: its own, or the engine's default when it names none
/// or one the page doesn't have.
pub fn profile_of<'a>(
    profiles: &'a [EncoderProfileInfo],
    id: Option<&EncoderProfileId>,
) -> &'a EncoderProfile {
    id.and_then(|id| profiles.iter().find(|p| &p.profile_id == id))
        .map_or(&EncoderProfile::DEFAULT, |p| &p.profile)
}

/// The bitrate an output aims for, in kbps: its video rate control's target plus its
/// audio bitrate, since `kbps` counts both. `None` when the video rate control is one
/// this page doesn't know.
pub fn target_kbps(profile: &EncoderProfile) -> Option<u32> {
    match profile.video.rate_control {
        RateControl::Cbr { kbps } | RateControl::Vbr { kbps, .. } => {
            Some(kbps.saturating_add(profile.audio.kbps))
        }
        _ => None,
    }
}

/// The details rows' video line: codec and rate control.
pub fn video_line(profile: &EncoderProfile) -> String {
    let codec = match profile.video.codec {
        VideoCodec::H264 => "H.264",
        VideoCodec::Hevc => "HEVC",
        VideoCodec::Av1 => "AV1",
        _ => "an unknown codec",
    };
    match profile.video.rate_control {
        RateControl::Cbr { kbps } => format!("{codec} · {kbps} kbps CBR"),
        RateControl::Vbr { kbps, max_kbps } => {
            format!("{codec} · {kbps} kbps VBR (peak {max_kbps})")
        }
        _ => codec.to_owned(),
    }
}

/// The details rows' audio line.
pub fn audio_line(profile: &EncoderProfile) -> String {
    let codec = match profile.audio.codec {
        AudioCodec::Aac => "AAC",
        _ => "an unknown codec",
    };
    format!("{codec} · {} kbps", profile.audio.kbps)
}

/// A byte count with a unit: B, kB, MB or GB, decimal.
pub fn bytes(n: u64) -> String {
    const UNITS: [(&str, f64); 3] = [("GB", 1e9), ("MB", 1e6), ("kB", 1e3)];
    let value = n as f64;
    for (unit, size) in UNITS {
        if value >= size {
            return format!("{:.1} {unit}", value / size);
        }
    }
    format!("{n} B")
}

/// The chart's vertical range in kbps. Around a target, as the prototype's 4–7 Mbps
/// around 6 Mbps (two thirds to seven sixths of it), widened to fit the data; with no
/// target, the data's own range.
pub fn chart_range(samples: &VecDeque<u32>, target: Option<u32>) -> (f64, f64) {
    let lowest = samples.iter().copied().min().map_or(0.0, f64::from);
    let highest = samples.iter().copied().max().map_or(0.0, f64::from);
    let (low, high) = match target {
        Some(target) => {
            let target = f64::from(target);
            (
                (target * 2.0 / 3.0).min(lowest),
                (target * 7.0 / 6.0).max(highest),
            )
        }
        None => (lowest, highest),
    };
    if high - low < 1.0 {
        (low, low + 1.0)
    } else {
        (low, high)
    }
}

/// The chart's y for `kbps` in `range`, top down.
fn chart_y(kbps: f64, (low, high): (f64, f64)) -> f64 {
    CHART_H - (kbps - low) / (high - low) * CHART_H
}

/// The chart line's `points`: the newest sample at the right edge, one step a sample
/// over [`CHART_SAMPLES`], so a short history fills from the right as time does.
pub fn chart_points(samples: &VecDeque<u32>, range: (f64, f64)) -> String {
    let step = CHART_W / (CHART_SAMPLES - 1) as f64;
    let start = CHART_SAMPLES - samples.len().min(CHART_SAMPLES);
    samples
        .iter()
        .enumerate()
        .map(|(i, &kbps)| {
            let x = (start + i) as f64 * step;
            format!("{x:.1},{:.1}", chart_y(f64::from(kbps), range))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The sample under the pointer, `fraction` of the way across the chart (0 the left
/// edge, 1 the right): the nearest one, as [`chart_points`] places them from the right.
/// Left of the oldest sample it is the oldest. `None` with no samples.
pub fn hovered_sample(fraction: f64, len: usize) -> Option<usize> {
    let len = len.min(CHART_SAMPLES);
    if len == 0 {
        return None;
    }
    let slot = (fraction.clamp(0.0, 1.0) * (CHART_SAMPLES - 1) as f64).round() as usize;
    Some(slot.saturating_sub(CHART_SAMPLES - len).min(len - 1))
}

/// What the chart's hover shows for sample `index` of `samples`: where it sits, as
/// percentages of the chart's width and height, and its tooltip ("6.12 Mbps · 14 s
/// ago", or "· now" for the newest; a tick comes about once a second).
#[derive(Clone, Debug, PartialEq)]
pub struct Hover {
    /// Its x, in the chart's user units.
    pub x: f64,
    /// Its x, as a percentage of the chart's width.
    pub x_pct: f64,
    /// Its y, as a percentage of the chart's height.
    pub y_pct: f64,
    /// The tooltip's text.
    pub text: String,
}

/// The hover at sample `index` of `samples`, drawn in `range`.
pub fn hover_at(samples: &VecDeque<u32>, index: usize, range: (f64, f64)) -> Option<Hover> {
    let kbps = *samples.get(index)?;
    let len = samples.len().min(CHART_SAMPLES);
    let step = CHART_W / (CHART_SAMPLES - 1) as f64;
    let x = (CHART_SAMPLES - len + index) as f64 * step;
    let ago = samples.len() - 1 - index;
    let when = if ago == 0 {
        "now".to_owned()
    } else {
        format!("{ago} s ago")
    };
    Some(Hover {
        x,
        x_pct: x / CHART_W * 100.0,
        y_pct: chart_y(f64::from(kbps), range) / CHART_H * 100.0,
        text: format!("{} · {when}", mbps(kbps)),
    })
}

/// How the tooltip sits against the hover line: from its left edge in the chart's left
/// 30%, ending at it in the right 30%, centred on it between, as the prototype's.
pub fn tooltip_shift(x_pct: f64) -> &'static str {
    if x_pct > 70.0 {
        "-100%"
    } else if x_pct < 30.0 {
        "0%"
    } else {
        "-50%"
    }
}

/// The Stream stats panel. Reads the open session from [`SessionContext`] context.
#[component]
pub fn StreamStats() -> impl IntoView {
    let Some(session) = use_context::<SessionContext>() else {
        return view! { <p class="placeholder">"Not connected."</p> }.into_any();
    };
    let rows = RwSignal::new(Vec::<OutputRow>::new());
    let profiles = RwSignal::new(Vec::<EncoderProfileInfo>::new());
    let readings = RwSignal::new(Readings::default());
    let picked = RwSignal::new(None::<OutputId>);
    let problem = RwSignal::new(None::<String>);
    let loads = StoredValue::new(0_u64);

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
                    problem.try_set(None);
                    rows.try_set(snapshot.outputs);
                    profiles.try_set(snapshot.encoders);
                }
                Err(error) => {
                    problem.try_set(Some(error));
                }
            }
        });
    };

    if let Some(open) = session.get() {
        let mut events = open.control.events();
        drop(open);
        reload();
        spawn_local(async move {
            while let Some(event) = events.next().await {
                match event {
                    Event::StateChanged { .. } | Event::EventsDropped { .. } => reload(),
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
                    Event::StatsTick { outputs, .. } => {
                        readings.try_update(|r| r.observe(&outputs));
                    }
                    _ => {}
                }
            }
        });
    }

    let shown = Memo::new(move |_| {
        let picked = picked.get();
        rows.with(|rows| shown_output(rows, picked.as_ref()))
    });
    let row = Memo::new(move |_| {
        let id = shown.get()?;
        rows.with(|rows| rows.iter().find(|row| row.info.output_id == id).cloned())
    });
    let stats = Memo::new(move |_| {
        let id = shown.get()?;
        readings.with(|r| r.latest.get(&id).cloned())
    });
    let live = move || row.with(|row| row.as_ref().is_some_and(|row| is_live(row.state)));
    let profile = Memo::new(move |_| {
        let id = row.with(|row| {
            row.as_ref()
                .and_then(|row| row.info.encoder_profile.clone())
        });
        profiles.with(|profiles| *profile_of(profiles, id.as_ref()))
    });
    let target = move || profile.with(target_kbps);
    let samples = move || {
        let Some(id) = shown.get() else {
            return VecDeque::new();
        };
        readings.with(|r| r.history.get(&id).cloned().unwrap_or_default())
    };

    let picker = move || {
        let ids: Vec<OutputId> =
            rows.with(|rows| rows.iter().map(|row| row.info.output_id.clone()).collect());
        (ids.len() > 1).then(|| {
            let current = shown.get().map(|id| id.to_string()).unwrap_or_default();
            view! {
                <select
                    class="stats-output"
                    aria-label="Output"
                    prop:value=current
                    on:change=move |event| {
                        picked.set(Some(OutputId::new(event_target_value(&event))));
                    }
                >
                    {ids
                        .into_iter()
                        .map(|id| {
                            let value = id.to_string();
                            view! { <option value=value.clone()>{value.clone()}</option> }
                        })
                        .collect_view()}
                </select>
            }
        })
    };

    // The sample under the pointer, while it is over the chart.
    let hovered = RwSignal::new(None::<usize>);
    let series = Memo::new(move |_| samples());
    let has_data = Memo::new(move |_| live() && series.with(|s| !s.is_empty()));
    let range = move || series.with(|s| chart_range(s, target()));
    let hover = move || {
        let index = hovered.get()?;
        series.with(|s| hover_at(s, index.min(s.len().checked_sub(1)?), range()))
    };
    let on_move = move |event: leptos::ev::PointerEvent| {
        let Some(chart) = event
            .current_target()
            .and_then(|target| target.dyn_into::<leptos::web_sys::Element>().ok())
        else {
            return;
        };
        let rect = chart.get_bounding_client_rect();
        if rect.width() <= 0.0 {
            return;
        }
        let fraction = (f64::from(event.client_x()) - rect.left()) / rect.width();
        let index = series.with_untracked(|s| hovered_sample(fraction, s.len()));
        if hovered.get_untracked() != index {
            hovered.set(index);
        }
    };
    let chart = move || {
        if !has_data.get() {
            return view! {
                <div class="stats-nodata">
                    <Icon name="wave" size=18 />
                    <span>
                        {move || if live() { "No data yet" } else { "No data until the output starts" }}
                    </span>
                </div>
            }
            .into_any();
        }
        let target_line = move || {
            target().map(|kbps| {
                let y = format!("{:.1}", chart_y(f64::from(kbps), range()));
                view! {
                    <line
                        x1="0"
                        x2=CHART_W
                        y1=y.clone()
                        y2=y
                        class="target"
                        stroke-dasharray="3 3"
                        vector-effect="non-scaling-stroke"
                    />
                }
            })
        };
        let points = move || series.with(|s| chart_points(s, range()));
        let hover_line = move || {
            hover().map(|h| {
                let x = format!("{:.1}", h.x);
                view! {
                    <line
                        x1=x.clone()
                        x2=x
                        y1="0"
                        y2=CHART_H
                        class="hover"
                        vector-effect="non-scaling-stroke"
                    />
                }
            })
        };
        let hover_marks = move || {
            hover().map(|h| {
                view! {
                    <span
                        class="stats-hover-dot"
                        style:left=format!("{:.2}%", h.x_pct)
                        style:top=format!("{:.2}%", h.y_pct)
                    ></span>
                    <span
                        class="stats-hover-tip mono"
                        aria-hidden="true"
                        style:left=format!("{:.2}%", h.x_pct)
                        style:transform=format!("translateX({})", tooltip_shift(h.x_pct))
                    >
                        {h.text}
                    </span>
                }
            })
        };
        let caption = move || {
            target().map_or_else(
                || "bitrate".to_owned(),
                |kbps| format!("target {:.1} Mbps · dashed", f64::from(kbps) / 1000.0),
            )
        };
        view! {
            <div
                class="stats-chart-box"
                on:pointermove=on_move
                on:pointerleave=move |_| hovered.set(None)
                on:pointercancel=move |_| hovered.set(None)
            >
                <svg
                    class="stats-chart"
                    viewBox=format!("0 0 {CHART_W} {CHART_H}")
                    preserveAspectRatio="none"
                    role="img"
                    aria-label="Bitrate over the last two minutes"
                >
                    {target_line}
                    <line
                        x1="0"
                        x2=CHART_W
                        y1=CHART_H
                        y2=CHART_H
                        class="baseline"
                        vector-effect="non-scaling-stroke"
                    />
                    <polyline
                        points=points
                        class="line"
                        fill="none"
                        stroke-width="2"
                        vector-effect="non-scaling-stroke"
                    />
                    {hover_line}
                </svg>
                {hover_marks}
            </div>
            <div class="stats-axis">
                <span>"2 min ago"</span>
                <span>{caption}</span>
                <span>"now"</span>
            </div>
        }
        .into_any()
    };

    view! {
        <section class="stream-stats">
            <h2 class="visually-hidden">"Stream stats"</h2>
            {move || problem.get().map(|p| view! { <p class="problem" role="alert">{p}</p> })}
            {move || {
                if row.with(Option::is_none) {
                    return view! {
                        <p class="placeholder">
                            "No outputs yet. Add a stream or a recording in Outputs to see its stats here."
                        </p>
                    }
                        .into_any();
                }
                view! {
                    <div class="stats-status">
                        <span class="stats-pill" class:live=live>
                            <span class="dot"></span>
                            {move || if live() { "Live" } else { "Ready" }}
                        </span>
                        <span
                            class="stats-title"
                            title=move || row.with(|row| row.as_ref().map(describe_row))
                        >
                            {move || {
                                row.with(|row| {
                                    row.as_ref().map(|row| target_summary(&row.info.kind, row.recordings_folder.as_deref()))
                                })
                            }}
                        </span>
                        <span class="stats-uptime mono">
                            {move || uptime(
                                stats.with(|s| s.as_ref().map(|s| s.uptime_ms)).filter(|_| live()),
                            )}
                        </span>
                    </div>
                    {picker}
                    <div class="stats-tiles">
                        <div class="stats-tile">
                            <span class="label">"Bitrate"</span>
                            <span class="value mono">
                                {move || {
                                    stats
                                        .with(|s| s.as_ref().map(|s| mbps(s.kbps)))
                                        .filter(|_| live())
                                        .unwrap_or_else(|| "–".into())
                                }}
                            </span>
                            <span class="sub">
                                {move || {
                                    if !live() {
                                        return "Not live".to_owned();
                                    }
                                    target()
                                        .map_or_else(
                                            || "no target".to_owned(),
                                            |kbps| format!("target {}", mbps(kbps)),
                                        )
                                }}
                            </span>
                        </div>
                        <div class="stats-tile">
                            <span class="label">"Dropped frames"</span>
                            <span class="value mono">
                                {move || {
                                    stats
                                        .with(|s| s.as_ref().map(|s| s.dropped_frames.to_string()))
                                        .filter(|_| live())
                                        .unwrap_or_else(|| "–".into())
                                }}
                            </span>
                            <span class="sub">
                                {move || {
                                    stats
                                        .with(|s| s.as_ref().map(dropped_share))
                                        .filter(|_| live())
                                        .unwrap_or_else(|| "Not live".into())
                                }}
                            </span>
                        </div>
                    </div>
                    {move || {
                        let health = stats
                            .with(|s| s.as_ref().map(|s| s.health))
                            .filter(|_| live());
                        let (label, note, class) = health_text(health);
                        view! {
                            <p class=format!("stats-health {class}") role="status" title=note>
                                <span class="dot"></span>
                                <span class="title">{format!("Health: {label}")}</span>
                                <span class="note">{note}</span>
                            </p>
                        }
                    }}
                    <div class="stats-chart-head">
                        <span class="eyebrow">"Bitrate"</span>
                        <span>"Last 2 min"</span>
                    </div>
                    {chart}
                    <dl class="stats-details">
                        <dt>"Video"</dt>
                        <dd class="mono">{move || profile.with(video_line)}</dd>
                        <dt>"Audio"</dt>
                        <dd class="mono">{move || profile.with(audio_line)}</dd>
                        <dt>"Sent"</dt>
                        <dd class="mono">
                            {move || {
                                stats
                                    .with(|s| {
                                        s.as_ref().map(|s| format!("{} · {} frames", bytes(s.bytes), s.frames))
                                    })
                                    .unwrap_or_else(|| "–".into())
                            }}
                        </dd>
                        <dt>"Other drops"</dt>
                        <dd class="mono">
                            {move || {
                                stats
                                    .with(|s| s.as_ref().map(|s| s.dropped_packets.to_string()))
                                    .unwrap_or_else(|| "–".into())
                            }}
                        </dd>
                    </dl>
                }
                    .into_any()
            }}
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::{
        Readings, audio_line, bytes, chart_points, chart_range, dropped_share, health_text,
        hover_at, hovered_sample, mbps, shown_output, target_kbps, tooltip_shift, uptime,
        video_line,
    };
    use crate::panels::outputs::OutputRow;
    use jstream_control::protocol::{
        EncoderProfile, FilterChains, OutputHealth, OutputId, OutputInfo, OutputKind, OutputState,
        OutputStatsInfo, RateControl, RecordContainer, RtmpTarget, VideoCodec,
    };
    use std::collections::VecDeque;

    fn stats(id: &str, uptime_ms: u64, kbps: u32) -> OutputStatsInfo {
        OutputStatsInfo {
            output_id: OutputId::new(id),
            uptime_ms,
            bytes: 0,
            frames: 0,
            kbps,
            dropped_frames: 0,
            dropped_packets: 0,
            health: OutputHealth::Good,
        }
    }

    fn row(id: &str, stream: bool, state: OutputState) -> OutputRow {
        let kind = if stream {
            OutputKind::Rtmp {
                target: RtmpTarget::Generic {
                    url: "rtmp://127.0.0.1/live".into(),
                },
            }
        } else {
            OutputKind::Record {
                path: "/tmp/a.mp4".into(),
                container: RecordContainer::Mp4,
                folder: false,
            }
        };
        OutputRow {
            info: OutputInfo {
                output_id: OutputId::new(id),
                kind,
                encoder_profile: None,
                filters: FilterChains::default(),
                video_mix: None,
                audio_buses: vec![jstream_control::protocol::BusId::master()],
            },
            state,
            key_set: true,
            cleartext: false,
            recording_file: None,
            recordings_folder: None,
            failure: None,
        }
    }

    #[test]
    fn readings_keep_two_minutes_and_forget_stopped_outputs() {
        let mut readings = Readings::default();
        for s in 0..130 {
            readings.observe(&[stats("a", s * 1000, u32::try_from(s).unwrap_or(0))]);
        }
        let a = &readings.history[&OutputId::new("a")];
        assert_eq!(a.len(), 120);
        assert_eq!(a.front(), Some(&10));
        assert_eq!(a.back(), Some(&129));

        // Started again: its uptime went down, so its history starts over.
        readings.observe(&[stats("a", 500, 7), stats("b", 1000, 9)]);
        assert_eq!(readings.history[&OutputId::new("a")], VecDeque::from([7]));
        assert_eq!(readings.latest.len(), 2);

        // Stopped: the tick leaves it out.
        readings.observe(&[stats("b", 2000, 9)]);
        assert!(!readings.latest.contains_key(&OutputId::new("a")));
        assert!(!readings.history.contains_key(&OutputId::new("a")));
    }

    #[test]
    fn the_panel_shows_the_pick_then_a_running_stream() {
        let rows = vec![
            row("rec", false, OutputState::Active),
            row("s1", true, OutputState::Stopped),
            row("s2", true, OutputState::Active),
        ];
        assert_eq!(shown_output(&rows, None), Some(OutputId::new("s2")));
        assert_eq!(
            shown_output(&rows, Some(&OutputId::new("rec"))),
            Some(OutputId::new("rec"))
        );
        // A pick that went away falls back.
        assert_eq!(
            shown_output(&rows, Some(&OutputId::new("gone"))),
            Some(OutputId::new("s2"))
        );
        let idle = vec![
            row("rec", false, OutputState::Active),
            row("s1", true, OutputState::Stopped),
        ];
        assert_eq!(shown_output(&idle, None), Some(OutputId::new("rec")));
        let stopped = vec![
            row("rec", false, OutputState::Stopped),
            row("s1", true, OutputState::Stopped),
        ];
        assert_eq!(shown_output(&stopped, None), Some(OutputId::new("s1")));
        assert_eq!(shown_output(&[], None), None);
    }

    #[test]
    fn the_figures_read_as_the_prototype_shows_them() {
        assert_eq!(uptime(None), "--:--:--");
        assert_eq!(uptime(Some(3_723_456)), "01:02:03");
        assert_eq!(mbps(6_012), "6.01 Mbps");
        let mut s = stats("a", 0, 0);
        assert_eq!(dropped_share(&s), "0.00% this run");
        s.frames = 990;
        s.dropped_frames = 10;
        assert_eq!(dropped_share(&s), "1.00% this run");
        assert_eq!(bytes(999), "999 B");
        assert_eq!(bytes(45_750_000), "45.8 MB");
        assert_eq!(health_text(Some(OutputHealth::Good)).0, "Excellent");
        assert_eq!(health_text(Some(OutputHealth::Fair)).0, "OK");
        assert_eq!(health_text(None).0, "Waiting");

        let mut profile = EncoderProfile::DEFAULT;
        // Video and audio, as `kbps` counts both.
        assert_eq!(target_kbps(&profile), Some(8160));
        assert_eq!(video_line(&profile), "H.264 · 8000 kbps CBR");
        assert_eq!(audio_line(&profile), "AAC · 160 kbps");
        profile.video.codec = VideoCodec::Av1;
        profile.video.rate_control = RateControl::Vbr {
            kbps: 8000,
            max_kbps: 12000,
        };
        assert_eq!(video_line(&profile), "AV1 · 8000 kbps VBR (peak 12000)");
    }

    #[test]
    fn the_chart_spans_the_target_and_fills_from_the_right() {
        let samples = VecDeque::from([6000, 6000]);
        assert_eq!(chart_range(&samples, Some(6000)), (4000.0, 7000.0));
        // Data outside the band widens it.
        let wide = VecDeque::from([3000, 8000]);
        assert_eq!(chart_range(&wide, Some(6000)), (3000.0, 8000.0));
        // Flat data with no target still has a range.
        assert_eq!(chart_range(&samples, None), (6000.0, 6001.0));
        // Two samples: the last two steps of the width, at 6000 of 4000..7000.
        assert_eq!(
            chart_points(&samples, (4000.0, 7000.0)),
            "238.0,21.3 240.0,21.3"
        );
    }

    #[test]
    fn the_hover_reads_the_nearest_sample_and_how_long_ago() {
        assert_eq!(hovered_sample(0.5, 0), None);
        // A full window: the slot under the pointer.
        assert_eq!(hovered_sample(0.0, 120), Some(0));
        assert_eq!(hovered_sample(1.0, 120), Some(119));
        assert_eq!(hovered_sample(0.5, 120), Some(60));
        // Three samples fill the right edge; left of them is the oldest.
        assert_eq!(hovered_sample(0.1, 3), Some(0));
        assert_eq!(hovered_sample(1.0, 3), Some(2));
        assert_eq!(hovered_sample(2.0, 3), Some(2));

        let samples = VecDeque::from([6000, 5000, 6120]);
        let range = (4000.0, 7000.0);
        let newest = hover_at(&samples, 2, range).expect("a hover");
        assert_eq!(newest.text, "6.12 Mbps · now");
        assert!((newest.x_pct - 100.0).abs() < 1e-9);
        let older = hover_at(&samples, 1, range).expect("a hover");
        assert_eq!(older.text, "5.00 Mbps · 1 s ago");
        assert!((older.y_pct - 200.0 / 3.0).abs() < 1e-9, "{older:?}");
        assert_eq!(hover_at(&samples, 3, range), None);

        assert_eq!(tooltip_shift(10.0), "0%");
        assert_eq!(tooltip_shift(50.0), "-50%");
        assert_eq!(tooltip_shift(90.0), "-100%");
    }
}
