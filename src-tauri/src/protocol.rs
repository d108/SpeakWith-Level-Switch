/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! The contract between the window, the sleep observer and the audio thread.
//!
//! Everything that crosses a boundary is here: [`Cmd`] goes **in** over the `mpsc` channel
//! (from the Tauri commands in `lib.rs` and from [`crate::sleep`]), and [`LevelFrame`] comes
//! **out** on the `"level"` event at 10 Hz. `src/types.ts` is the hand-written TypeScript
//! mirror of the serialised half, so a field renamed here is a field renamed there.
//!
//! The quiet vocabulary lives here too — [`QuietReason`], [`QuietReasons`], [`QuietEdge`] and
//! the `should_close` rule — because it is the part of the contract [`crate::sleep`] speaks.
//! None of this owns a device or a thread; [`crate::audio`] re-exports the public types, so
//! `audio::Cmd` and `audio::LevelFrame` remain valid paths.

use crate::latch::Verb;
use crate::meter::ChannelLevel;

/// What the UI can change while the tool runs.
#[derive(Debug, Clone)]
pub enum Cmd {
    /// One of SpeakWith's two saved microphone slots, as the window's only input choice.
    ///
    /// `slot` is `"A"` / `"B"` or `None` for "nothing chosen yet"; `device_name` is the name
    /// SpeakWith has saved in that slot, `None` when the slot is empty (which means "system
    /// default" **inside SpeakWith** — not a name this tool can meter). The pair travels
    /// together because they are read from the same defaults domain at the same instant; a
    /// slot letter without its device name would be a state where the meter and the URL
    /// disagree about which microphone this is.
    SetSlot {
        slot: Option<String>,
        device_name: Option<String>,
    },
    SetChannels(Vec<usize>),
    SetThreshold(f32),
    SetHolds { sound_sec: f64, silence_sec: f64 },
    /// `None` means "nothing is selected" — the latch keeps deciding but nothing is sent,
    /// and the UI says so. `bundle_id` is that build's defaults domain, where its slots live.
    SetApp {
        path: Option<String>,
        scheme: String,
        bundle_id: Option<String>,
    },
    /// Should a `start` be preceded by a URL that makes the chosen slot SpeakWith's active
    /// input? Off by default — see `set_speakwith_input` on [`crate::audio::Config`].
    SetSpeakWithInput(bool),
    SetPaused(bool),
    /// Close the microphone and stop deciding, because the Mac is going quiet.
    ///
    /// **Not `SetPaused`.** Pausing keeps the stream open — that is what the threshold gets
    /// set against — and writes `watching: false` to `level_trigger.json`. Quiet does neither:
    /// it drops the Core Audio input so an open mic cannot be what holds the Mac awake, and
    /// leaves the user's Watching switch exactly where they left it.
    EnterQuiet(QuietReason),
    /// Withdraw one reason for being quiet. The microphone reopens only once every reason is
    /// withdrawn — see [`QuietReasons`].
    LeaveQuiet(QuietReason),
    Shutdown,
}

/// Why the microphone is closed.
///
/// Three, because no one of them is reliable on its own. Displays can sleep while `pmset`
/// never logs `Entering Sleep`, so [`Self::System`] alone would keep the input open all
/// night; and a sleep script that quiets the trigger *before* asking the Mac to sleep gets
/// no wake notification if the Mac then never sleeps, so [`Self::External`] needs its own
/// way out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuietReason {
    /// `NSWorkspaceScreensDidSleepNotification` — the displays went dark.
    Screens,
    /// `NSWorkspaceWillSleepNotification` — the system is about to sleep.
    System,
    /// Another process asked, over the distributed notification named in the GUI README.
    External,
}

/// The reasons currently in force. Quiet while **any** of them is set.
///
/// The clearing rule is the part worth reading: a wake event withdraws `External` as well as
/// its own reason. Without that, a sleep script that quiets the trigger and then fails to put
/// the Mac to sleep — which is what another process holding a power assertion causes —
/// would leave the trigger deaf until someone remembered to send resume by hand. A wake is
/// the strongest evidence available that the sleep the script was preparing for is over, one
/// way or the other.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct QuietReasons {
    screens: bool,
    system: bool,
    external: bool,
}

impl QuietReasons {
    pub fn any(&self) -> bool {
        self.screens || self.system || self.external
    }

    pub(crate) fn set(&mut self, reason: QuietReason) {
        match reason {
            QuietReason::Screens => self.screens = true,
            QuietReason::System => self.system = true,
            QuietReason::External => self.external = true,
        }
    }

    pub(crate) fn clear(&mut self, reason: QuietReason) {
        match reason {
            // `screensDidWake` and `didWake` each clear `External` too. See the type's note.
            QuietReason::Screens => {
                self.screens = false;
                self.external = false;
            }
            QuietReason::System => {
                self.system = false;
                self.external = false;
            }
            // A resume signal says nothing about the displays: if they are still dark, the
            // input stays closed.
            QuietReason::External => self.external = false,
        }
    }
}

/// May the input be closed right now?
///
/// **Pure, and separate from `audio::Session`, because `ActiveDevice` cannot be built in a test** —
/// it owns a live `cpal::Stream`. The rule it encodes is the one subtlety in the whole feature:
///
/// Quiet exists to stop an **idle** trigger holding the Mac awake. A take this tool started is
/// not idle. If the input were dropped mid-take the latch's `dictating` claim would go with it,
/// no `power-off` would ever be sent — quiet deliberately sends nothing — and SpeakWith would
/// transcribe the room until somebody noticed. The display idle timer makes that an ordinary
/// case rather than a contrived one: this is a hands-free trigger, so a long take has no HID
/// input in it at all, and `coreaudiod` asserts `PreventUserIdleSystemSleep` for an open input
/// but **not** `PreventUserIdleDisplaySleep`.
///
/// So closing waits for the take to end on its own silence hold, and the Mac staying awake
/// until then is the correct outcome, not a leak.
///
/// `has_device` is in the rule for the case that would otherwise wait forever: with no open
/// input the latch is ticked with `None` or not at all, so `dictating` would never clear.
pub(crate) fn should_close(quiet: bool, dictating: bool, has_device: bool) -> bool {
    quiet && !(dictating && has_device)
}

/// What a command did to the quiet state, so [`crate::audio::run`] can emit once on the way in and re-time
/// its ticks on the way out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuietEdge {
    Entered,
    Left,
    Unchanged,
}

/// Coarse state for the status line, in the words the status line uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TriggerState {
    /// Paused by the user. Nothing is being decided and SpeakWith is left as it is.
    Paused,
    /// The microphone is **closed** because the Mac went quiet — displays asleep, system
    /// sleeping, or a sleep script asked. Distinct from `Paused`, which keeps metering, and
    /// reported so the window cannot sit on a stale `Listening` while the input is shut: a
    /// deaf trigger that looks alive is the worst thing this tool can be.
    Quiet,
    /// Quiet was requested, but a take this tool started is still running, so the input
    /// stays open until the silence hold ends. The status line has to say this: otherwise
    /// a sleep-script quiet looks like it did nothing, because the take is still on screen.
    QuietHold,
    /// No input device matched the chosen name.
    NoDevice,
    /// The device is open but has delivered nothing for at least one interval.
    NotDelivering,
    /// Listening, below the threshold.
    Listening,
    /// Above the threshold, waiting out the sound hold.
    Rising,
    /// Dictating because this tool started it.
    Dictating,
    /// Below the threshold while dictating, waiting out the silence hold.
    Falling,
}

/// One tick, as the UI receives it. Emitted on the `"level"` event at 10 Hz.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelFrame {
    /// Milliseconds since the process started. A monotonic stamp, so a frame that arrives
    /// out of order can be dropped by the UI rather than drawn.
    pub ts: u64,
    pub per_channel: Vec<ChannelLevel>,
    pub monitored: Vec<usize>,
    /// The number compared against the threshold. `None` for a dead interval, which the UI
    /// draws differently from silence.
    pub activity_db: Option<f32>,
    pub state: TriggerState,
    pub threshold_db: f32,
    /// The device actually open, which may differ from the name the user typed.
    pub device: Option<String>,
    pub sample_rate: u32,
    /// Every monitored sample was exactly zero: connected, but sending digital silence.
    pub all_zero: bool,
    /// The user's own measured room floor, 10th percentile of the last minute.
    pub floor_db: Option<f32>,
    /// The user's own measured speech level, 90th percentile of the last minute.
    pub speech_db: Option<f32>,
    /// Most recent verb actually sent, and when, for the status line.
    pub last_verb: Option<Verb>,
    pub last_verb_ts: Option<u64>,
    /// Set when something needs saying: a device that vanished, an `open` that failed.
    pub notice: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_waits_for_a_take_to_end_before_closing_the_input() {
        // The rule in full, as a truth table over `should_close`. `ActiveDevice` owns a live
        // `cpal::Stream` and cannot be built in a test, which is exactly why the decision is a
        // free function rather than a method.
        //
        // The case that matters is the third row: the display idle timer can fire in the
        // middle of a take — this is a hands-free trigger, so a long take contains no HID input
        // at all — and dropping the input there would take the `dictating` claim with it. No
        // `power-off` would ever be sent, because quiet deliberately sends nothing, and
        // SpeakWith would transcribe the room until somebody noticed.
        assert!(!should_close(false, false, true), "awake: never close");
        assert!(!should_close(false, true, true), "awake mid-take: never close");
        assert!(
            !should_close(true, true, true),
            "quiet mid-take: wait for the silence hold"
        );
        assert!(
            should_close(true, false, true),
            "quiet, take finished: close now"
        );
        assert!(
            should_close(true, true, false),
            "quiet, claim but no device: close, because the latch can never clear it"
        );
        assert!(should_close(true, false, false), "quiet and idle: close");
    }

    #[test]
    fn the_quiet_state_serialises_as_the_window_reads_it() {
        // `src/types.ts` spells this `"quiet"`. An unmapped state renders as `undefined` in the
        // status line, which is the deaf-but-alive window this feature exists to prevent.
        let json = serde_json::to_string(&TriggerState::Quiet).unwrap();
        assert_eq!(json, r#""quiet""#);
        let hold = serde_json::to_string(&TriggerState::QuietHold).unwrap();
        assert_eq!(hold, r#""quietHold""#);
    }
}
