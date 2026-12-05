//! The Sequence panel's edits of several points at once, and from the keyboard: the
//! selection a marquee or a Ctrl/Shift-click makes, its copy and paste, a focused
//! point moved with the arrow keys, the length dragged on the ruler and the values a
//! scrub previews. All pure, tested natively; `sequence.rs` wires them to the lanes.

use crate::panels::sequence::{add_point, move_point};
use jstream_control::protocol::{LanePoint, TimelineInfo, TimelineLane};
use std::collections::BTreeSet;

/// A point in the open sequence: its lane's index and its own.
pub type PointRef = (usize, usize);

/// How far an arrow key moves a focused point: 100 ms or 1 % of the range, and with
/// Shift a second or 10 %.
pub fn nudge(key: &str, shift: bool) -> Option<(i64, f32)> {
    let (ms, value) = if shift { (1000, 0.1) } else { (100, 0.01) };
    match key {
        "ArrowLeft" => Some((-ms, 0.0)),
        "ArrowRight" => Some((ms, 0.0)),
        "ArrowUp" => Some((0, value)),
        "ArrowDown" => Some((0, -value)),
        _ => None,
    }
}

/// Point `n` of `points` moved by `by` (ms, value), kept between its neighbours and
/// within the sequence: whether it moved.
pub fn nudge_point(points: &mut [LanePoint], n: usize, by: (i64, f32), duration_ms: u32) -> bool {
    let Some(p) = points.get(n) else {
        return false;
    };
    let before = (p.at_ms, p.value.get());
    let at = (i64::from(p.at_ms) + by.0).clamp(0, i64::from(duration_ms)) as u32;
    move_point(points, n, at, p.value.get() + by.1, duration_ms);
    points
        .get(n)
        .is_some_and(|q| (q.at_ms, q.value.get()) != before)
}

/// The points of `points` inside the box from `from` to `to`, each as (ms, value), in
/// any order of corners: their indices.
pub fn in_box(points: &[LanePoint], from: (u32, f32), to: (u32, f32)) -> Vec<usize> {
    let (t0, t1) = (from.0.min(to.0), from.0.max(to.0));
    let (v0, v1) = (from.1.min(to.1), from.1.max(to.1));
    points
        .iter()
        .enumerate()
        .filter(|(_, p)| (t0..=t1).contains(&p.at_ms) && (v0..=v1).contains(&p.value.get()))
        .map(|(n, _)| n)
        .collect()
}

/// Copied points: each with the channel of the lane it came from, its time made
/// relative to the earliest copied.
#[derive(Clone, Debug, PartialEq)]
pub struct Copied {
    /// The points, as (channel ID, point at a relative time).
    pub points: Vec<(String, LanePoint)>,
    /// How long the copied span lasts, first point to last, in ms.
    pub span_ms: u32,
    /// Where the earliest copied point sat, in ms.
    pub from_ms: u32,
}

/// The selected points of `t`, copied; `None` when none of them is there.
pub fn copy(t: &TimelineInfo, selected: &BTreeSet<PointRef>) -> Option<Copied> {
    let picked: Vec<(String, LanePoint)> = selected
        .iter()
        .filter_map(|&(l, p)| {
            let lane = t.lanes.get(l)?;
            Some((lane.target.channel.clone(), lane.points.get(p)?.clone()))
        })
        .collect();
    let from_ms = picked.iter().map(|(_, p)| p.at_ms).min()?;
    let to_ms = picked.iter().map(|(_, p)| p.at_ms).max().unwrap_or(from_ms);
    Some(Copied {
        points: picked
            .into_iter()
            .map(|(c, mut p)| {
                p.at_ms -= from_ms;
                (c, p)
            })
            .collect(),
        span_ms: to_ms - from_ms,
        from_ms,
    })
}

/// Pastes `copied` into `t`, its earliest point at `at_ms`: into lane `into` when the
/// points all came from one lane, otherwise each into the lane of its own channel (a
/// point whose channel has no lane here is left out). A point past the sequence's end is
/// left out, and one landing on a point's time replaces that point. Returns the pasted
/// points, as they sit once the lanes are back in time order.
pub fn paste(
    t: &mut TimelineInfo,
    copied: &Copied,
    at_ms: u32,
    into: Option<usize>,
) -> BTreeSet<PointRef> {
    let one_lane = copied
        .points
        .first()
        .map(|(c, _)| c)
        .filter(|c| copied.points.iter().all(|(o, _)| o == *c))
        .is_some();
    let mut landed: Vec<(usize, u32)> = Vec::new();
    for (channel, point) in &copied.points {
        let lane = match into.filter(|l| one_lane && *l < t.lanes.len()) {
            Some(l) => l,
            None => match t.lanes.iter().position(|l| &l.target.channel == channel) {
                Some(l) => l,
                None => continue,
            },
        };
        let Some(at) = at_ms
            .checked_add(point.at_ms)
            .filter(|a| *a <= t.duration_ms)
        else {
            continue;
        };
        let points = &mut t.lanes[lane].points;
        let n = add_point(points, at, point.value.get());
        points[n].curve = point.curve;
        landed.push((lane, at));
    }
    landed
        .into_iter()
        .filter_map(|(l, at)| {
            let n = t.lanes[l].points.iter().position(|p| p.at_ms == at)?;
            Some((l, n))
        })
        .collect()
}

/// Removes the selected points of `t`: whether any went.
pub fn remove(t: &mut TimelineInfo, selected: &BTreeSet<PointRef>) -> bool {
    let mut any = false;
    for (l, lane) in t.lanes.iter_mut().enumerate() {
        let before = lane.points.len();
        let mut n = 0;
        lane.points.retain(|_| {
            let keep = !selected.contains(&(l, n));
            n += 1;
            keep
        });
        any |= lane.points.len() < before;
    }
    any
}

/// The sequence's length a drag of its end to `at_ms` gives: snapped to a tenth of a
/// second unless `free`, at least a tenth and at most an hour.
pub fn dragged_length(at_ms: f64, free: bool) -> u32 {
    let ms = at_ms.clamp(100.0, 3_600_000.0);
    let ms = if free {
        ms.round()
    } else {
        (ms / 100.0).round() * 100.0
    };
    ms as u32
}

/// What a scrub to `at_ms` previews: each of `lanes` that is on, as (its channel, the lane's
/// value there), each starting from `from` (its channel's value when the scrub began,
/// by lane) where it has no point at 0.
pub fn scrub_values(lanes: &[TimelineLane], at_ms: u32, from: &[f32]) -> Vec<(String, f32)> {
    lanes
        .iter()
        .enumerate()
        .filter(|(_, l)| l.on)
        .map(|(n, l)| {
            let start = from.get(n).copied().unwrap_or(0.0);
            (
                l.target.channel.clone(),
                l.value_at(f64::from(at_ms), start).clamp(0.0, 1.0),
            )
        })
        .collect()
}

/// Moves the lanes at `from` (in any order) so they sit, in the order they were, just
/// before the lane that was at `before` (or at the end, for an index past the last).
/// Whether anything moved.
pub fn move_lanes<T>(lanes: &mut Vec<T>, from: &[usize], before: usize) -> bool {
    let mut from: Vec<usize> = from.iter().copied().filter(|&i| i < lanes.len()).collect();
    from.sort_unstable();
    from.dedup();
    if from.is_empty() || from.contains(&before) {
        return false;
    }
    let before = before.min(lanes.len());
    // Where they land, among the lanes left once they are taken out.
    let at = before - from.iter().filter(|&&i| i < before).count();
    let mut taken = Vec::with_capacity(from.len());
    for &i in from.iter().rev() {
        taken.push(lanes.remove(i));
    }
    taken.reverse();
    let unchanged = from.iter().enumerate().all(|(k, &i)| i == at + k);
    for (k, lane) in taken.into_iter().enumerate() {
        lanes.insert(at + k, lane);
    }
    !unchanged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::sequence::empty_sequence;
    use jstream_control::protocol::{Finite32, LaneCurve, LaneTarget, TimelineId};

    fn point(at_ms: u32, value: f32) -> LanePoint {
        LanePoint {
            at_ms,
            value: Finite32::new(value).expect("finite"),
            curve: LaneCurve::Linear,
        }
    }

    fn lane(channel: &str, points: Vec<LanePoint>) -> TimelineLane {
        TimelineLane {
            target: LaneTarget {
                channel: channel.into(),
            },
            points,
            on: true,
        }
    }

    fn sequence() -> TimelineInfo {
        let mut t = empty_sequence(TimelineId::new("seq_1"), "S".into());
        t.duration_ms = 10_000;
        t.lanes = vec![
            lane(
                "glow",
                vec![point(0, 0.0), point(1000, 0.5), point(2000, 1.0)],
            ),
            lane("dim", vec![point(500, 0.2), point(1500, 0.8)]),
        ];
        t
    }

    fn set(refs: &[PointRef]) -> BTreeSet<PointRef> {
        refs.iter().copied().collect()
    }

    #[test]
    fn arrows_nudge_by_a_tenth_or_a_second_and_stay_between_neighbours() {
        assert_eq!(nudge("ArrowRight", false), Some((100, 0.0)));
        assert_eq!(nudge("ArrowLeft", true), Some((-1000, 0.0)));
        assert_eq!(nudge("ArrowUp", false), Some((0, 0.01)));
        assert_eq!(nudge("ArrowDown", true), Some((0, -0.1)));
        assert_eq!(nudge("Enter", false), None);
        let mut t = sequence();
        let points = &mut t.lanes[0].points;
        assert!(nudge_point(points, 1, (100, 0.0), 10_000));
        assert_eq!(points[1].at_ms, 1100);
        // A second right stops short of the next point.
        assert!(nudge_point(points, 1, (1000, 0.0), 10_000));
        assert_eq!(points[1].at_ms, 1999);
        // At the top, up changes nothing.
        assert!(!nudge_point(points, 2, (0, 0.1), 10_000));
        assert!(nudge_point(points, 2, (0, -0.1), 10_000));
        assert!((points[2].value.get() - 0.9).abs() < 1e-6);
        assert!(!nudge_point(points, 9, (100, 0.0), 10_000));
    }

    #[test]
    fn a_box_takes_the_points_inside_it_from_any_corner() {
        let t = sequence();
        let points = &t.lanes[0].points;
        assert_eq!(in_box(points, (500, 0.0), (2500, 1.0)), [1, 2]);
        assert_eq!(in_box(points, (2500, 0.6), (500, 0.4)), [1]);
        assert!(in_box(points, (3000, 0.0), (4000, 1.0)).is_empty());
    }

    #[test]
    fn copied_points_paste_at_a_time_into_their_lanes_or_one_lane() {
        let mut t = sequence();
        let copied = copy(&t, &set(&[(0, 1), (1, 1)])).expect("two points");
        assert_eq!(copied.from_ms, 1000);
        assert_eq!(copied.span_ms, 500);
        // From two lanes: each goes back into its own lane, from 5 s.
        let pasted = paste(&mut t, &copied, 5000, Some(0));
        assert_eq!(t.lanes[0].points.last().map(|p| p.at_ms), Some(5000));
        assert_eq!(t.lanes[1].points.last().map(|p| p.at_ms), Some(5500));
        assert_eq!(pasted, set(&[(0, 3), (1, 2)]));
        // From one lane: into the lane asked for.
        let one = copy(&t, &set(&[(1, 0), (1, 1)])).expect("two");
        paste(&mut t, &one, 8000, Some(0));
        let times: Vec<u32> = t.lanes[0].points.iter().map(|p| p.at_ms).collect();
        assert_eq!(times, [0, 1000, 2000, 5000, 8000, 9000]);
        // Past the end, a point is left out; nothing selected copies nothing.
        let pasted = paste(&mut t, &one, 9500, None);
        assert_eq!(pasted.len(), 1);
        assert!(copy(&t, &BTreeSet::new()).is_none());
    }

    #[test]
    fn the_selection_is_removed_across_lanes() {
        let mut t = sequence();
        assert!(remove(&mut t, &set(&[(0, 0), (0, 2), (1, 1)])));
        assert_eq!(t.lanes[0].points.len(), 1);
        assert_eq!(t.lanes[0].points[0].at_ms, 1000);
        assert_eq!(t.lanes[1].points.len(), 1);
        assert!(!remove(&mut t, &set(&[(5, 0)])));
    }

    #[test]
    fn a_dragged_length_snaps_and_stays_within_limits() {
        assert_eq!(dragged_length(4321.0, false), 4300);
        assert_eq!(dragged_length(4321.4, true), 4321);
        assert_eq!(dragged_length(-50.0, false), 100);
        assert_eq!(dragged_length(9e9, false), 3_600_000);
    }

    #[test]
    fn a_scrub_previews_each_lane_that_is_on() {
        let mut t = sequence();
        t.lanes[1].on = false;
        let values = scrub_values(&t.lanes, 500, &[0.0, 0.3]);
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].0, "glow");
        assert!((values[0].1 - 0.25).abs() < 1e-6);
        // Past the last point it holds.
        assert!((scrub_values(&t.lanes, 9000, &[0.0])[0].1 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn lanes_move_before_the_lane_they_are_dropped_on() {
        let mut v = vec!['a', 'b', 'c', 'd', 'e'];
        assert!(move_lanes(&mut v, &[3], 1));
        assert_eq!(v, ['a', 'd', 'b', 'c', 'e']);
        // Down, to the end.
        assert!(move_lanes(&mut v, &[0], 9));
        assert_eq!(v, ['d', 'b', 'c', 'e', 'a']);
        // A group's lanes together, in their order.
        assert!(move_lanes(&mut v, &[4, 1], 0));
        assert_eq!(v, ['b', 'a', 'd', 'c', 'e']);
        // Onto itself, or just before the lane after it: nothing moves.
        assert!(!move_lanes(&mut v, &[2], 2));
        assert!(!move_lanes(&mut v, &[2], 3));
        assert!(!move_lanes(&mut v, &[0, 1], 2));
        assert_eq!(v, ['b', 'a', 'd', 'c', 'e']);
    }
}
