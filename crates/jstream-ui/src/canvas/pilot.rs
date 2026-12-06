//! Pilot mode on the canvas: walking a 3D scene in the first person (`pilot.*`).
//!
//! The canvas toolbar's Pilot button turns pilot mode on or off for the scene shown
//! (`pilot.set_enabled`), as a hotkey or a deck key can from anywhere. While it is on, a
//! click on the canvas locks the pointer and drives the pilot: W A S D (or the arrows)
//! walk, Shift runs, Space jumps and the mouse looks; F switches between walking and
//! flying, where Space rises and C sinks; E uses what the pilot looks at, an item a
//! `pilot` binding uses; driving a vehicle, Q and E roll it. Esc frees the pointer and stops driving, leaving
//! pilot mode on; Esc again turns it off. The engine moves the pilot: the canvas only sends
//! what the keys hold and how far the mouse moved (`pilot.input`), once a frame while
//! either changes and four times a second while a key is held.
//!
//! This module is the arithmetic: which key does what, and the controls a frame sends.
//! The canvas (`mod.rs`) holds the keys, the pointer lock and the frames.

use crate::canvas::camera;
use jstream_control::protocol::{
    Action, Finite32, MAX_PILOT_LOOK_DEG, PilotControls, PilotMode, PilotSwitch, SceneId,
};

/// Degrees the pilot turns per pixel the mouse moves: fly mode's.
pub const LOOK_DEG_PER_PX: f32 = camera::ORBIT_DEG_PER_PX * 0.5;
/// The longest the canvas waits between two inputs while a key is held, in milliseconds,
/// so the engine, which lets go of controls not repeated within a second, keeps walking.
pub const RESEND_MS: f64 = 250.0;

/// What a held key asks of the pilot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Forward (W, ↑).
    Forward,
    /// Back (S, ↓).
    Back,
    /// Left (A, ←).
    Left,
    /// Right (D, →).
    Right,
    /// Run (Shift).
    Run,
    /// Jump, or rise when flying (Space).
    Up,
    /// Sink when flying (C).
    Down,
    /// Roll a vehicle left (Q).
    RollLeft,
    /// Roll a vehicle right, or use what the pilot looks at on foot or flying (E).
    RollRight,
}

impl Key {
    /// The key at physical position `code` (`KeyboardEvent.code`), so the keys sit where
    /// a game's do on any layout. `None` for any other key.
    pub fn of_code(code: &str) -> Option<Key> {
        Some(match code {
            "KeyW" | "ArrowUp" => Key::Forward,
            "KeyS" | "ArrowDown" => Key::Back,
            "KeyA" | "ArrowLeft" => Key::Left,
            "KeyD" | "ArrowRight" => Key::Right,
            "ShiftLeft" | "ShiftRight" => Key::Run,
            "Space" => Key::Up,
            "KeyC" => Key::Down,
            "KeyQ" => Key::RollLeft,
            "KeyE" => Key::RollRight,
            _ => return None,
        })
    }

    fn bit(self) -> u16 {
        1 << self as u8
    }
}

/// The keys held down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keys(u16);

impl Keys {
    /// Holds `key` down, or lets it go.
    pub fn set(&mut self, key: Key, down: bool) {
        if down {
            self.0 |= key.bit();
        } else {
            self.0 &= !key.bit();
        }
    }

    /// Whether `key` is held.
    pub fn held(self, key: Key) -> bool {
        self.0 & key.bit() != 0
    }

    /// Whether a key that moves the pilot is held.
    pub fn moving(self) -> bool {
        self.0 & !Key::Run.bit() != 0
    }
}

fn finite(v: f32) -> Finite32 {
    Finite32::new(v).unwrap_or(Finite32::ZERO)
}

/// The controls `keys` and a mouse move of `dx`, `dy` pixels (down positive, as the
/// browser gives it) send: a look within the protocol's range, up positive.
pub fn controls(keys: Keys, (dx, dy): (f32, f32)) -> PilotControls {
    let axis =
        |plus: Key, minus: Key| f32::from(i8::from(keys.held(plus)) - i8::from(keys.held(minus)));
    let look =
        |px: f32| finite((px * LOOK_DEG_PER_PX).clamp(-MAX_PILOT_LOOK_DEG, MAX_PILOT_LOOK_DEG));
    PilotControls {
        moves: [
            finite(axis(Key::Right, Key::Left)),
            finite(axis(Key::Up, Key::Down)),
            finite(axis(Key::Forward, Key::Back)),
        ],
        look: [look(dx), look(-dy)],
        run: keys.held(Key::Run),
        jump: keys.held(Key::Up),
        roll: finite(axis(Key::RollRight, Key::RollLeft)),
        // E rolls a vehicle, and on foot or flying uses what the pilot looks at.
        use_item: keys.held(Key::RollRight),
    }
}

/// The `pilot.set_enabled` the Pilot button sends for `scene`.
pub fn switch(scene: SceneId, enabled: PilotSwitch) -> Action {
    Action::PilotSetEnabled {
        scene_id: Some(scene),
        enabled,
        mode: None,
        vehicle: None,
    }
}

/// Whether the key at `code` switches the pilot between walking and flying (F).
pub fn switches_mode(code: &str) -> bool {
    code == "KeyF"
}

/// The other of walking and flying, from `mode`: `None` in a vehicle, which F leaves.
pub fn other(mode: PilotMode) -> Option<PilotMode> {
    match mode {
        PilotMode::Walk => Some(PilotMode::Fly),
        PilotMode::Fly => Some(PilotMode::Walk),
        PilotMode::Vehicle => None,
    }
}

/// The `pilot.set_enabled` that switches the pilot of `scene` from `mode` to the other
/// one, keeping it on: `None` in a vehicle.
pub fn other_mode(scene: SceneId, mode: PilotMode) -> Option<Action> {
    Some(Action::PilotSetEnabled {
        scene_id: Some(scene),
        enabled: PilotSwitch::On,
        mode: Some(other(mode)?),
        vehicle: None,
    })
}

/// The `pilot.input` that sends `controls` for `scene`.
pub fn input(scene: SceneId, controls: PilotControls) -> Action {
    Action::PilotInput {
        scene_id: scene,
        controls,
    }
}

/// Whether a frame at `now` sends `next`, after `last` was sent at `sent` (both in
/// milliseconds): when the controls changed (a roll or use key alone included), the
/// mouse moved, or a held key is due to be repeated.
pub fn due(next: &PilotControls, last: Option<&PilotControls>, now: f64, sent: f64) -> bool {
    let looked = next.look != [Finite32::ZERO; 2];
    let held = next.moves != [Finite32::ZERO; 3] || next.roll != Finite32::ZERO;
    match last {
        None => true,
        Some(last) => {
            looked
                || next.moves != last.moves
                || next.run != last.run
                || next.jump != last.jump
                || next.roll != last.roll
                || next.use_item != last.use_item
                || (held && now - sent >= RESEND_MS)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_walk_and_the_mouse_looks() {
        let mut keys = Keys::default();
        keys.set(Key::Forward, true);
        keys.set(Key::Left, true);
        keys.set(Key::Run, true);
        let sent = controls(keys, (10.0, -4.0));
        assert_eq!(sent.moves.map(Finite32::get), [-1.0, 0.0, 1.0]);
        assert!(sent.run);
        assert_eq!(
            sent.look[0].get(),
            10.0 * LOOK_DEG_PER_PX,
            "right turns right"
        );
        assert_eq!(sent.look[1].get(), 4.0 * LOOK_DEG_PER_PX, "up looks up");
        keys.set(Key::Forward, false);
        keys.set(Key::Back, true);
        assert_eq!(controls(keys, (0.0, 0.0)).moves[2].get(), -1.0);
        // Opposite keys cancel.
        keys.set(Key::Right, true);
        assert_eq!(controls(keys, (0.0, 0.0)).moves[0].get(), 0.0);
        // A wild mouse move is held to the protocol's range.
        let spun = controls(Keys::default(), (1e6, 0.0));
        assert_eq!(spun.look[0].get(), MAX_PILOT_LOOK_DEG);
        assert_eq!(spun.problem(), None);
    }

    #[test]
    fn keys_sit_where_a_games_do() {
        assert_eq!(Key::of_code("KeyW"), Some(Key::Forward));
        assert_eq!(Key::of_code("ArrowLeft"), Some(Key::Left));
        assert_eq!(Key::of_code("ShiftRight"), Some(Key::Run));
        assert_eq!(Key::of_code("KeyQ"), Some(Key::RollLeft));
        assert_eq!(Key::of_code("KeyZ"), None);
        let mut keys = Keys::default();
        keys.set(Key::Run, true);
        assert!(!keys.moving(), "Shift alone moves nothing");
        keys.set(Key::Right, true);
        assert!(keys.moving());
    }

    #[test]
    fn space_jumps_or_rises_and_f_switches_mode() {
        let mut keys = Keys::default();
        keys.set(Key::Up, true);
        let up = controls(keys, (0.0, 0.0));
        assert!(up.jump, "Space jumps a walker");
        assert_eq!(up.moves[1].get(), 1.0, "and raises a flyer");
        keys.set(Key::Up, false);
        keys.set(Key::Down, true);
        assert_eq!(controls(keys, (0.0, 0.0)).moves[1].get(), -1.0, "C sinks");
        assert_eq!(Key::of_code("Space"), Some(Key::Up));
        assert!(switches_mode("KeyF") && !switches_mode("KeyG"));
        let scene = SceneId::new("a");
        assert!(other_mode(scene.clone(), PilotMode::Vehicle).is_none());
        assert!(matches!(
            other_mode(scene, PilotMode::Walk).expect("walking"),
            Action::PilotSetEnabled {
                enabled: PilotSwitch::On,
                mode: Some(PilotMode::Fly),
                ..
            }
        ));
    }

    #[test]
    fn input_goes_when_it_changes_and_a_held_key_repeats() {
        let still = PilotControls::default();
        let mut keys = Keys::default();
        keys.set(Key::Forward, true);
        let walk = controls(keys, (0.0, 0.0));
        assert!(due(&still, None, 0.0, 0.0), "the first input goes");
        assert!(
            !due(&still, Some(&still), 1000.0, 0.0),
            "nothing held, nothing new"
        );
        assert!(due(&walk, Some(&still), 10.0, 0.0), "a key went down");
        assert!(!due(&walk, Some(&walk), 100.0, 0.0), "held, not yet due");
        assert!(due(&walk, Some(&walk), RESEND_MS, 0.0), "held and due");
        let look = controls(Keys::default(), (1.0, 0.0));
        assert!(due(&look, Some(&still), 1.0, 0.0), "the mouse moved");
    }

    #[test]
    fn e_or_q_alone_goes_and_a_held_roll_repeats() {
        let still = PilotControls::default();
        let mut keys = Keys::default();
        keys.set(Key::RollRight, true);
        let used = controls(keys, (0.0, 0.0));
        assert!(
            due(&used, Some(&still), 10.0, 0.0),
            "E went down, standing still"
        );
        assert!(due(&still, Some(&used), 20.0, 10.0), "and came up");
        keys.set(Key::RollRight, false);
        keys.set(Key::RollLeft, true);
        let rolling = controls(keys, (0.0, 0.0));
        assert!(due(&rolling, Some(&still), 10.0, 0.0), "Q went down");
        assert!(
            !due(&rolling, Some(&rolling), 100.0, 0.0),
            "held, not yet due"
        );
        assert!(
            due(&rolling, Some(&rolling), RESEND_MS, 0.0),
            "held and due"
        );
    }
}
