/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! The trigger itself: threshold, sound hold, silence hold — and nothing else.
//!
//! A pure struct with an injected clock, so both edges and every hold can be tested without
//! a microphone, a window, or a sleep. One behaviour is easy to "fix" by accident — see
//! [`Latch::tick`].

use std::time::{Duration, Instant};

/// What the trigger asks SpeakWith to do. Deliberately only these two.
///
/// `start` and `power-off` — never `stop` (which keeps the microphone held, so the next
/// `start` is swallowed in standby) and never `power-on` (which takes no dictation). The two
/// wrong verbs both leave a user watching a meter move while nothing is transcribed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verb {
    Start,
    PowerOff,
}

impl Verb {
    /// The path component of `speakwith://live-dictation/<verb>`.
    pub fn url_path(self) -> &'static str {
        match self {
            Verb::Start => "start",
            Verb::PowerOff => "power-off",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holds {
    /// How long the level must stay up before dictation starts. Zero by default: a delay
    /// here is a delay before the first word is captured.
    pub sound: Duration,
    /// How long it must stay down before the microphone is released.
    pub silence: Duration,
}

impl Default for Holds {
    fn default() -> Self {
        Self {
            sound: Duration::ZERO,
            silence: Duration::from_secs(2),
        }
    }
}

#[derive(Debug)]
pub struct Latch {
    pub threshold_db: f32,
    pub holds: Holds,
    above_since: Option<Instant>,
    below_since: Option<Instant>,
    dictating: bool,
    /// Has this process seen the level *below* the threshold yet?
    ///
    /// Until it has, an above-threshold tick is not an edge — it is whatever was already
    /// happening when the latch was built, and this latch did not cause it. The first
    /// below→above crossing after launch is the first edge. See [`Latch::tick`].
    ///
    /// **[`Latch::reset`] deliberately leaves this alone.** The question it answers is about
    /// the *process*, not about the latch's own run: a pause, a slot change or a restored
    /// "watching on" all call `reset`, and re-arming there would hand back exactly the
    /// take-seizure this flag exists to prevent — `startup` restoring a watching session
    /// calls `reset` twice (once for the slot's device, once for the un-pause) before the
    /// first tick ever lands.
    seen_below: bool,
}

impl Latch {
    pub fn new(threshold_db: f32, holds: Holds) -> Self {
        Self {
            threshold_db,
            holds,
            above_since: None,
            below_since: None,
            dictating: false,
            seen_below: false,
        }
    }

    /// Does the latch believe SpeakWith is dictating because of it?
    pub fn is_dictating(&self) -> bool {
        self.dictating
    }

    /// Is the latch still waiting for its first below→above crossing?
    ///
    /// True until a live tick has been seen under the threshold. While it is true the latch
    /// decides nothing, however loud the input is — so the window must not report "Sound —
    /// starting" for a level that will not start anything. See [`Latch::tick`].
    pub fn awaiting_first_crossing(&self) -> bool {
        !self.seen_below
    }

    /// One interval's decision.
    ///
    /// `activity_db` is `None` when the device delivered **no frames**. That is not quiet —
    /// it is an input that has stopped reporting — so this returns early before touching
    /// either timer. That has one consequence worth stating out loud because it looks like
    /// a bug and is not:
    ///
    /// **A dead stretch still counts towards stopping.** `below_since` keeps its old
    /// timestamp across every dead interval, so if the level was already under the threshold
    /// when the device went quiet and quiet frames resume after the hold has elapsed, the
    /// very next live tick fires `power-off`. The alternative — clearing `below_since` on a
    /// dead interval — would mean a receiver that stutters never releases the microphone at
    /// all. Pinned by `a_dead_stretch_still_counts_towards_stopping`.
    ///
    /// **A level that is already up when the process starts is not an edge.** The first
    /// below→above crossing after launch is. Without that rule, the default −100 dBFS
    /// threshold — which sits *below* the microphone's own floor, so it is satisfied by a
    /// silent room — makes the first live tick a `start`, and from then on the latch believes
    /// it owns a take it did not begin. Raise the threshold later and the silence hold ends a
    /// dictation session the user started by hand. A `sound` hold of zero must not turn
    /// "already loud at process start" into that crossing either, which is why the gate is
    /// checked before `above_since` is armed rather than folded into the hold. `power-off`
    /// needs no separate gate: it is reachable only from `dictating`, which only this edge
    /// can set. Pinned by `a_level_already_up_at_launch_is_not_an_edge` here and by
    /// `audio::tests::a_restored_watching_session_waits_for_a_crossing`.
    pub fn tick(&mut self, now: Instant, activity_db: Option<f32>) -> Option<Verb> {
        let db = activity_db?;

        if db >= self.threshold_db {
            self.below_since = None;
            if !self.seen_below {
                // Not a crossing: the level was never observed down. Hold the sound timer at
                // rest too, so the hold starts from the crossing and not from launch.
                self.above_since = None;
                return None;
            }
            let since = *self.above_since.get_or_insert(now);
            if !self.dictating && now.duration_since(since) >= self.holds.sound {
                self.dictating = true;
                return Some(Verb::Start);
            }
        } else {
            self.above_since = None;
            // A live tick under the threshold. Whatever was happening at launch, the level is
            // down now, so the next rise is this latch's own edge. A dead interval never
            // reaches here, so an input that merely stopped reporting cannot arm it.
            self.seen_below = true;
            let since = *self.below_since.get_or_insert(now);
            if self.dictating && now.duration_since(since) >= self.holds.silence {
                self.dictating = false;
                return Some(Verb::PowerOff);
            }
        }
        None
    }

    /// Forget everything without sending anything.
    ///
    /// Used when the user pauses and when the device is swapped. It deliberately does **not**
    /// emit `power-off`: pausing means "stop deciding", and SpeakWith is left as it is.
    /// Taking the microphone away from a user mid-sentence because they clicked Pause on a
    /// meter would be the surprising reading.
    ///
    /// `seen_below` is **not** cleared: see the field's own note. It records something about
    /// this process, not about this run of the latch, and clearing it would let a pause and
    /// an un-pause manufacture the launch-time seizure all over again.
    pub fn reset(&mut self) {
        self.above_since = None;
        self.below_since = None;
        self.dictating = false;
    }

    /// Put the launch gate back, so the next crossing has to be a real below→above one.
    ///
    /// **The one caller is leaving sleep quiet**, and it is deliberately not part of
    /// [`Self::reset`] — see `seen_below`'s own note for why pausing and slot changes must
    /// leave that flag alone. A wake is the case where the reasoning inverts rather than
    /// repeats: `seen_below` claims "this process has watched the level fall at least once",
    /// and after hours with the input closed that claim is about a different evening. A
    /// television or a radio left playing is above the threshold the instant the stream
    /// reopens, and without re-arming, the first tick after waking would send `start`.
    pub fn rearm_launch_gate(&mut self) {
        self.seen_below = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    /// A latch that has already seen the level down once at `base`, so the next rise is a
    /// real below→above crossing.
    ///
    /// Every test below about an ordinary edge starts here, because a latch straight out of
    /// `new` deliberately ignores a level that was already up — the launch gate, which has
    /// its own tests. −130 dBFS is under every threshold these tests use, and a *live* tick
    /// is required: a dead interval (`None`) must not arm the gate.
    fn primed(base: Instant, threshold_db: f32, holds: Holds) -> Latch {
        let mut l = Latch::new(threshold_db, holds);
        assert_eq!(l.tick(base, Some(-130.0)), None);
        l
    }

    fn latch_at(base: Instant) -> Latch {
        primed(base, -60.0, Holds::default())
    }

    fn latch() -> Latch {
        Latch::new(-60.0, Holds::default())
    }

    #[test]
    fn rising_past_the_threshold_starts_at_once_with_no_sound_hold() {
        let t0 = Instant::now();
        let mut l = latch();
        assert_eq!(l.tick(t0, Some(-70.0)), None);
        assert_eq!(l.tick(at(t0, 100), Some(-30.0)), Some(Verb::Start));
        assert!(l.is_dictating());
    }

    #[test]
    fn exactly_at_the_threshold_counts_as_sound() {
        // `>=`. A user who sets the threshold to their measured speech
        // level should get a trigger, not a coin toss.
        let t0 = Instant::now();
        let mut l = latch_at(t0);
        assert_eq!(l.tick(t0, Some(-60.0)), Some(Verb::Start));
    }

    #[test]
    fn start_waits_out_the_sound_hold() {
        let t0 = Instant::now();
        let mut l = primed(
            t0,
            -60.0,
            Holds {
                sound: Duration::from_millis(500),
                silence: Duration::from_secs(2),
            },
        );
        assert_eq!(l.tick(t0, Some(-30.0)), None);
        assert_eq!(l.tick(at(t0, 400), Some(-30.0)), None);
        assert_eq!(l.tick(at(t0, 500), Some(-30.0)), Some(Verb::Start));
    }

    #[test]
    fn a_dip_below_the_threshold_restarts_the_sound_hold() {
        let t0 = Instant::now();
        let mut l = primed(
            t0,
            -60.0,
            Holds {
                sound: Duration::from_millis(500),
                silence: Duration::from_secs(2),
            },
        );
        l.tick(t0, Some(-30.0));
        l.tick(at(t0, 400), Some(-90.0));
        // The clock restarts from the dip, so 500 ms after t0 is too early now.
        assert_eq!(l.tick(at(t0, 500), Some(-30.0)), None);
        assert_eq!(l.tick(at(t0, 900), Some(-30.0)), None);
        assert_eq!(l.tick(at(t0, 1000), Some(-30.0)), Some(Verb::Start));
    }

    #[test]
    fn quiet_stops_only_after_the_silence_hold() {
        let t0 = Instant::now();
        let mut l = latch_at(t0);
        l.tick(t0, Some(-30.0));
        assert_eq!(l.tick(at(t0, 100), Some(-90.0)), None);
        assert_eq!(l.tick(at(t0, 2000), Some(-90.0)), None);
        // The hold runs from the first quiet tick (100 ms), not from the start.
        assert_eq!(l.tick(at(t0, 2100), Some(-90.0)), Some(Verb::PowerOff));
        assert!(!l.is_dictating());
    }

    #[test]
    fn a_word_inside_the_silence_hold_cancels_the_stop() {
        let t0 = Instant::now();
        let mut l = latch_at(t0);
        l.tick(t0, Some(-30.0));
        l.tick(at(t0, 500), Some(-90.0));
        l.tick(at(t0, 1000), Some(-30.0)); // still dictating, timer cleared
        // The hold restarts from this tick, so it expires at 2600 + 2000, not at 2000 after
        // the first quiet tick.
        assert_eq!(l.tick(at(t0, 2600), Some(-90.0)), None);
        assert_eq!(l.tick(at(t0, 4500), Some(-90.0)), None);
        assert_eq!(l.tick(at(t0, 4600), Some(-90.0)), Some(Verb::PowerOff));
    }

    #[test]
    fn neither_verb_repeats_while_the_state_holds() {
        let t0 = Instant::now();
        let mut l = latch_at(t0);
        assert_eq!(l.tick(t0, Some(-30.0)), Some(Verb::Start));
        for i in 1..20 {
            assert_eq!(l.tick(at(t0, i * 100), Some(-30.0)), None);
        }
        assert_eq!(l.tick(at(t0, 2000), Some(-90.0)), None);
        assert_eq!(l.tick(at(t0, 4100), Some(-90.0)), Some(Verb::PowerOff));
        for i in 42..60 {
            assert_eq!(l.tick(at(t0, i * 100), Some(-90.0)), None);
        }
    }

    #[test]
    fn quiet_before_any_start_never_sends_power_off() {
        // Nothing to stop. Firing `power-off` here would take the microphone away from a
        // take the user started by hand.
        let t0 = Instant::now();
        let mut l = latch();
        for i in 0..100 {
            assert_eq!(l.tick(at(t0, i * 100), Some(-95.0)), None);
        }
    }

    #[test]
    fn a_dead_interval_decides_nothing() {
        let t0 = Instant::now();
        let mut l = latch();
        // Loud, then the device dies. The dead ticks must not start dictation...
        assert_eq!(l.tick(t0, Some(-90.0)), None);
        for i in 1..40 {
            assert_eq!(l.tick(at(t0, i * 100), None), None);
        }
        assert!(!l.is_dictating());
    }

    #[test]
    fn a_dead_stretch_does_not_hold_the_microphone_open() {
        // Dictating, then the device stops delivering entirely. The dead interval is not
        // quiet, so it cannot be the *reason* for a stop — but it must not suppress one
        // either. `below_since` was never armed, so the first quiet tick
        // after the outage arms it and the hold runs from there.
        let t0 = Instant::now();
        let mut l = latch_at(t0);
        assert_eq!(l.tick(t0, Some(-30.0)), Some(Verb::Start));
        for i in 1..60 {
            assert_eq!(l.tick(at(t0, i * 100), None), None);
        }
        assert!(l.is_dictating());
        assert_eq!(l.tick(at(t0, 6000), Some(-95.0)), None);
        assert_eq!(l.tick(at(t0, 8100), Some(-95.0)), Some(Verb::PowerOff));
    }

    #[test]
    fn a_dead_stretch_still_counts_towards_stopping() {
        // The behaviour kept on purpose, and the one a reader is most
        // likely to call a bug: quiet arms `below_since`, the device then goes dead for
        // longer than the hold, and the first live tick afterwards fires immediately. The
        // alternative — clearing the timer on a dead interval — means a stuttering receiver
        // never releases the microphone.
        let t0 = Instant::now();
        let mut l = latch_at(t0);
        assert_eq!(l.tick(t0, Some(-30.0)), Some(Verb::Start));
        assert_eq!(l.tick(at(t0, 100), Some(-95.0)), None); // arms the timer
        for i in 2..40 {
            assert_eq!(l.tick(at(t0, i * 100), None), None); // 3.8 s of nothing
        }
        assert_eq!(l.tick(at(t0, 4000), Some(-95.0)), Some(Verb::PowerOff));
    }

    #[test]
    fn a_dead_stretch_does_not_cancel_a_pending_start() {
        let t0 = Instant::now();
        let mut l = primed(
            t0,
            -60.0,
            Holds {
                sound: Duration::from_millis(500),
                silence: Duration::from_secs(2),
            },
        );
        assert_eq!(l.tick(t0, Some(-30.0)), None); // arms above_since
        assert_eq!(l.tick(at(t0, 200), None), None);
        assert_eq!(l.tick(at(t0, 600), Some(-30.0)), Some(Verb::Start));
    }

    #[test]
    fn reset_forgets_the_state_without_emitting_anything() {
        let t0 = Instant::now();
        let mut l = latch_at(t0);
        assert_eq!(l.tick(t0, Some(-30.0)), Some(Verb::Start));
        l.reset();
        assert!(!l.is_dictating());
        // Quiet after a reset sends nothing: the latch no longer claims the microphone, so
        // SpeakWith is left exactly as it is.
        for i in 1..60 {
            assert_eq!(l.tick(at(t0, i * 100), Some(-95.0)), None);
        }
        // And it can start again from scratch.
        assert_eq!(l.tick(at(t0, 6000), Some(-30.0)), Some(Verb::Start));
    }

    #[test]
    fn lowering_the_threshold_under_the_room_starts_on_the_next_tick() {
        // How both edges are proved without speaking: move the threshold, not the voice.
        let t0 = Instant::now();
        let mut l = Latch::new(-20.0, Holds::default());
        assert_eq!(l.tick(t0, Some(-70.0)), None);
        l.threshold_db = -90.0;
        assert_eq!(l.tick(at(t0, 100), Some(-70.0)), Some(Verb::Start));
        l.threshold_db = -20.0;
        assert_eq!(l.tick(at(t0, 200), Some(-70.0)), None);
        assert_eq!(l.tick(at(t0, 2300), Some(-70.0)), Some(Verb::PowerOff));
    }

    #[test]
    fn a_level_already_up_at_launch_is_not_an_edge() {
        // The default threshold is −100 dBFS, under the microphone's own floor, so a silent
        // room satisfies it. A latch that treated the first loud tick as a rising edge would
        // claim a take it never started — and `power-off` after the first silence hold would
        // end a dictation session the user began by hand.
        let t0 = Instant::now();
        let mut l = Latch::new(-100.0, Holds::default());
        for i in 0..40 {
            assert_eq!(l.tick(at(t0, i * 100), Some(-70.0)), None);
        }
        assert!(!l.is_dictating());
        assert!(l.awaiting_first_crossing());

        // Raising the threshold over the room is what finally puts the level *down*. That
        // tick arms the gate and, because nothing was ever claimed, sends nothing.
        l.threshold_db = -60.0;
        assert_eq!(l.tick(at(t0, 4000), Some(-70.0)), None);
        assert!(!l.awaiting_first_crossing());
        for i in 41..80 {
            assert_eq!(l.tick(at(t0, i * 100), Some(-70.0)), None);
        }

        // And now the first real crossing behaves exactly as it always did.
        assert_eq!(l.tick(at(t0, 8000), Some(-30.0)), Some(Verb::Start));
        assert_eq!(l.tick(at(t0, 8100), Some(-95.0)), None);
        assert_eq!(l.tick(at(t0, 10200), Some(-95.0)), Some(Verb::PowerOff));
    }

    #[test]
    fn a_zero_sound_hold_does_not_make_launch_itself_the_crossing() {
        // The hold is the obvious place to look for a fix and the wrong one: at `sound: 0`
        // there is no interval to wait out, so the gate has to be a separate question.
        let t0 = Instant::now();
        let mut l = latch();
        assert_eq!(l.holds.sound, Duration::ZERO);
        assert_eq!(l.tick(t0, Some(-10.0)), None);
        assert_eq!(l.tick(at(t0, 100), Some(-10.0)), None);
    }

    #[test]
    fn a_dead_interval_does_not_arm_the_launch_gate() {
        // "No frames" is not "the level is down". An input that has not reported since
        // launch must not make the next loud sample an edge.
        let t0 = Instant::now();
        let mut l = latch();
        for i in 0..20 {
            assert_eq!(l.tick(at(t0, i * 100), None), None);
        }
        assert!(l.awaiting_first_crossing());
        assert_eq!(l.tick(at(t0, 2000), Some(-10.0)), None);
    }

    #[test]
    fn a_reset_does_not_re_arm_the_launch_gate() {
        // `reset` runs on a pause, on a slot change and twice while a restored "watching on"
        // is being seeded. If any of those re-armed the gate, the restore would be free to
        // seize a live take — which is the whole reason the gate exists.
        let t0 = Instant::now();
        let mut l = latch();
        assert_eq!(l.tick(t0, Some(-10.0)), None);
        l.reset();
        assert!(l.awaiting_first_crossing());
        assert_eq!(l.tick(at(t0, 100), Some(-10.0)), None);

        // Conversely, a gate that was already cleared stays cleared: pausing and resuming
        // must not re-impose the wait on a user who has been watching for an hour.
        assert_eq!(l.tick(at(t0, 200), Some(-95.0)), None);
        l.reset();
        assert!(!l.awaiting_first_crossing());
        assert_eq!(l.tick(at(t0, 300), Some(-10.0)), Some(Verb::Start));
    }

    #[test]
    fn url_paths_are_the_two_verbs_speakwith_answers() {
        assert_eq!(Verb::Start.url_path(), "start");
        assert_eq!(Verb::PowerOff.url_path(), "power-off");
    }
}
