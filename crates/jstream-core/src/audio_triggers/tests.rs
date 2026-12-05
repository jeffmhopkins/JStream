use super::*;
use jstream_protocol::{BusId, MuteTo, SceneId};
use std::time::Duration;

fn rises(db: f32) -> DataOn {
    DataOn::Rises {
        level: Finite32::new(db).expect("finite"),
    }
}

fn falls(db: f32) -> DataOn {
    DataOn::Falls {
        level: Finite32::new(db).expect("finite"),
    }
}

/// A toggle of the master's mute, which has no release.
fn switch() -> Action {
    Action::BusMute {
        bus_id: BusId::new("master"),
        to: MuteTo::Toggle,
    }
}

/// A preview of a scene, which has none either; a scene switch is held as a press.
fn held() -> Action {
    Action::SceneSwitch {
        scene_id: SceneId::new("loud"),
        preset_id: None,
        via: Vec::new(),
    }
}

#[test]
fn a_crossing_is_measured_in_dbfs_from_the_floor() {
    // -90 dBFS is 0, 0 dBFS is 1: -45 is halfway.
    assert!(past(&rises(-45.0), 0.5));
    assert!(!past(&rises(-45.0), 0.49));
    assert!(past(&falls(-45.0), 0.49));
    assert!(!past(&falls(-45.0), 0.5));
    assert!(!past(&DataOn::Changes, 1.0));
}

#[test]
fn a_crossing_fires_once_when_crossed_and_not_from_where_it_starts() {
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut crossing = Crossing::default();
    let mut run = Vec::new();
    crossing.step(true, &switch(), at(0), &mut run);
    assert!(run.is_empty(), "already loud when it started");
    crossing.step(false, &switch(), at(100), &mut run);
    crossing.step(true, &switch(), at(200), &mut run);
    crossing.step(true, &switch(), at(300), &mut run);
    assert_eq!(run, vec![switch()], "once per crossing");
}

#[test]
fn a_crossing_within_the_gap_waits_for_it() {
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut crossing = Crossing::default();
    let mut run = Vec::new();
    crossing.step(false, &switch(), at(0), &mut run);
    crossing.step(true, &switch(), at(10), &mut run);
    crossing.step(false, &switch(), at(20), &mut run);
    crossing.step(true, &switch(), at(30), &mut run);
    assert_eq!(run.len(), 1, "the second is within the gap");
    crossing.step(true, &switch(), at(70), &mut run);
    assert_eq!(run.len(), 2, "and runs once the gap is over, still loud");
    crossing.step(false, &switch(), at(80), &mut run);
    crossing.step(true, &switch(), at(90), &mut run);
    crossing.step(false, &switch(), at(100), &mut run);
    crossing.step(true, &switch(), at(200), &mut run);
    assert_eq!(run.len(), 3, "a press held back and then quiet is dropped");
}

#[test]
fn an_audio_trigger_hears_through_a_reader_of_its_level() {
    let trigger = Trigger::Audio {
        audio: Some(BusId::new("music")),
        audio_source: None,
        measure: jstream_protocol::MotionMeasure::Peak,
        low_hz: None,
        high_hz: None,
        on: rises(-12.0),
    };
    let Some(MotionKind::Audio {
        audio,
        measure,
        floor_db,
        ceiling_db,
        ..
    }) = audio_kind(&trigger)
    else {
        panic!("an audio reader");
    };
    assert_eq!(audio, Some(BusId::new("music")));
    assert_eq!(measure, jstream_protocol::MotionMeasure::Peak);
    assert_eq!((floor_db.get(), ceiling_db.get()), (-90.0, 0.0));
    assert_eq!(
        crate::reactive::hearing_of(&audio_kind(&trigger).expect("a kind")),
        Some(crate::reactive::Hearing::Bus(BusId::new("music")))
    );
    let _ = held();
}
