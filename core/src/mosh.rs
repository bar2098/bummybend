//! The H.264 edit, shared by every platform's H.264 stage: which pieces of the compressed stream reach the
//! decoder, and how often. Each piece is one access unit (one coded picture).
//!
//! H.264 DROP KEYFRAMES: a keyframe carries a whole picture; the motion frames after it only say how to move and
//! adjust the picture before. Throw a keyframe away and the decoder paints the new motion onto the old picture.
//! H.264 REPEAT FRAMES: a motion frame sent several times moves and adjusts the picture several times over.
use crate::jpeg::{Rng, SEED};
use crate::patch::Patch;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Knobs {
    pub drop: f64,
    pub rep: f64,
    pub rep_x: f64,
}

impl Knobs {
    pub fn of(p: &Patch) -> Self {
        Knobs { drop: p.g("h264drop"), rep: p.g("h264rep"), rep_x: p.g("h264rep_x") }
    }
}

/// True while either H.264 effect is on.
pub fn on(p: &Patch) -> bool {
    p.on("h264drop") || p.on("h264rep")
}

/// KEYFRAME GAP knob -> frames from one keyframe to the next (fixed when an encoder starts).
pub fn gap(drop_x: f64) -> i64 {
    10 + (drop_x * 290.0).round_ties_even() as i64
}

pub struct Mosh {
    rng: Rng,
    first_key: bool,
}

impl Default for Mosh {
    fn default() -> Self {
        Mosh { rng: Rng(SEED), first_key: true }
    }
}

impl Mosh {
    /// How many times this access unit goes to the decoder. The first keyframe always goes through (the decoder
    /// needs one picture to start from); later ones may be thrown away (0). Motion frames may be sent several times.
    pub fn copies(&mut self, keyframe: bool, motion: bool, k: Knobs) -> usize {
        if keyframe {
            return if !std::mem::take(&mut self.first_key) && self.rng.chance(k.drop) { 0 } else { 1 };
        }
        if motion && self.rng.chance(k.rep) {
            2 + (k.rep_x * 6.0).round_ties_even() as usize
        } else {
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyframes_and_repeats() {
        let all = Knobs { drop: 1.0, rep: 1.0, rep_x: 0.5 };
        let mut m = Mosh::default();
        assert_eq!(m.copies(true, false, all), 1, "the first keyframe always goes through");
        assert!((0..50).all(|_| m.copies(true, false, all) == 0), "at full amount every later keyframe is thrown away");
        assert!((0..50).all(|_| m.copies(false, true, all) == 5), "2 + 6 * 0.5 copies of every motion frame");
        assert_eq!(m.copies(false, false, all), 1, "anything else passes once");
        let off = Knobs::default();
        let mut m = Mosh::default();
        assert!((0..50).all(|_| m.copies(true, false, off) == 1 && m.copies(false, true, off) == 1), "nothing changes at zero");
        // in between: some, not all
        let half = Knobs { drop: 0.5, rep: 0.5, rep_x: 0.0 };
        let mut m = Mosh::default();
        m.copies(true, false, half);
        let dropped = (0..400).filter(|_| m.copies(true, false, half) == 0).count();
        let doubled = (0..400).filter(|_| m.copies(false, true, half) == 2).count();
        assert!((120..280).contains(&dropped) && (120..280).contains(&doubled), "{dropped} {doubled}");
        assert_eq!((gap(0.0), gap(0.3), gap(1.0)), (10, 97, 300));
    }
}
