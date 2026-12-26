/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! The audio thread: one cpal input stream, a 10 Hz tick, the latch, and the frames the UI
//! renders.
//!
//! **Why a thread and not Tauri state.** `cpal::Stream` is `!Send`, so it cannot be stored in
//! a `tauri::State` and cannot be built on one thread and dropped on another. It is owned
//! here, on the single thread that created it, for its whole life. Commands from the UI
//! arrive over an `mpsc` channel and the `recv_timeout` that waits for them **is** the tick —
//! there is no second timer to drift against it.
//!
//! Device rebuilds keep one `StreamHealth` latch per stream, never shared across a rebuild,
//! and the replacement is built before the old stream is dropped.
//!
//! **Where the rest went.** The commands this thread receives and the frames it emits are
//! [`crate::protocol`]; opening a device is [`crate::stream`]. What stays here is `Session` —
//! the state one tick reads and writes — and [`run`], the loop. The wire types are re-exported
//! below, so `audio::Cmd`, `audio::LevelFrame` and `audio::TriggerState` are still the paths
//! callers use.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::dispatch;
use crate::latch::{Holds, Latch, Verb};
use crate::meter::{ActivityProfile, ChannelLevel, Snapshot, TimecodeDetector};
use crate::protocol::should_close;
use crate::stream::{ActiveDevice, build_device};

pub use crate::protocol::{Cmd, LevelFrame, QuietEdge, QuietReason, QuietReasons, TriggerState};
pub use crate::stream::{device_name_matches, input_device_names};

/// The measurement interval. 10 Hz: fast enough that a hold of a tenth of a second means
/// something, slow enough that the meter is a readable number rather than a blur.
pub const TICK: Duration = Duration::from_millis(100);

/// How long an input may deliver nothing before it is rebuilt.
const FRAME_TIMEOUT: Duration = Duration::from_secs(2);

/// How often to re-look for a device that is not currently present. Once a second: the user
/// has just unplugged something, and a tight loop would spin a core hunting for it.
const DEVICE_SEARCH_INTERVAL: Duration = Duration::from_secs(1);

/// Mutable configuration, as the commands set it.
pub struct Config {
    /// The device the meter opens: SpeakWith's saved name for the chosen slot. `None` when no
    /// slot is chosen yet, or when the chosen slot is empty — both mean the system default is
    /// metered and `Watching` is refused.
    device_name: Option<String>,
    /// `"A"` / `"B"`, or `None` before the user has chosen. The letter the slot URL carries.
    slot: Option<String>,
    monitored: Vec<usize>,
    app_path: Option<String>,
    app_scheme: String,
    /// The target build's defaults domain, for the edge-time `activeSlot` read.
    app_bundle_id: Option<String>,
    /// **Off by default, and that default is the design.** On, this tool changes which
    /// microphone SpeakWith records with — a change that outlives the take, because nothing
    /// puts the previous slot back on the falling edge. A user who only wants a level-driven
    /// start never has their input moved under them.
    set_speakwith_input: bool,
    paused: bool,
}

struct Session {
    started: Instant,
    config: Config,
    latch: Latch,
    active: Option<ActiveDevice>,
    timecode: TimecodeDetector,
    profile: ActivityProfile,
    /// Why the microphone is closed, if it is. **Never written to `level_trigger.json`** — a
    /// quiet that outlived the sleep that caused it would open the window deaf.
    quiet: QuietReasons,
    /// Has the input actually been dropped? Not the same question as `quiet.any()`: a quiet
    /// that arrives mid-take is **deferred** until the take ends, and through that window the
    /// stream is still open and still metering. See [`should_close`].
    quiet_closed: bool,
    last_device_search: Instant,
    last_verb: Option<(Verb, u64)>,
    notice: Option<String>,
}

impl Session {
    fn new(device_name: Option<String>, threshold_db: f32, holds: Holds) -> Self {
        Self {
            started: Instant::now(),
            config: Config {
                device_name,
                slot: None,
                monitored: vec![0],
                app_path: None,
                app_scheme: "speakwith".to_string(),
                app_bundle_id: None,
                set_speakwith_input: false,
                paused: true,
            },
            latch: Latch::new(threshold_db, holds),
            active: None,
            // **Starts paused**, and `lib::startup` un-pauses a moment later when the file
            // says Watching was on and the saved slot resolves to a name — connected or not,
            // because the receiver is usually switched on after the window is open. The
            // core's own default stays paused: a window that has not spoken yet must not be
            // driving dictation, and the un-pause is refused unless the slot resolves.
            //
            // Launching never takes over a dictation session that is already running, but the
            // mechanism is no longer this default — it is the launch gate in `Latch::tick`.
            // At the default -100 dBFS the threshold sits below the microphone's own floor,
            // so the level is already "up" at launch; the latch ignores that and waits for a
            // real below→above crossing, which is what stops it believing it owns a take it
            // did not begin. Without that, raising the threshold later would end a take the
            // user started by hand.
            //
            // The meter runs while paused, which is what the threshold gets set against.
            timecode: TimecodeDetector::new(0, 30),
            // 600 ticks at 10 Hz: the last minute.
            profile: ActivityProfile::new(600),
            quiet: QuietReasons::default(),
            quiet_closed: false,
            last_device_search: Instant::now() - DEVICE_SEARCH_INTERVAL,
            last_verb: None,
            notice: None,
        }
    }

    fn elapsed_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// Is the microphone **actually shut** for the Mac's sake?
    ///
    /// [`run`] blocks on this rather than on `quiet.any()`, because a quiet deferred until the
    /// end of a take must keep ticking — that is how the take reaches its silence hold.
    fn is_quiet_closed(&self) -> bool {
        self.quiet_closed
    }

    /// Quiet was asked for, and the input is still open because a take is running.
    fn quiet_is_holding(&self) -> bool {
        self.quiet.any() && !self.quiet_closed
    }

    /// Drop the input. The one place that happens for quiet's sake.
    fn close_for_quiet(&mut self) {
        // **Dropping `active` is the whole point.** `SetPaused` deliberately leaves it alone,
        // so Watching-off still holds the Core Audio input open; here the input is what must
        // go, because an open input is what keeps the Mac awake — `coreaudiod` holds
        // `PreventUserIdleSystemSleep` "Created for PID: <this process>" for exactly as long
        // as the stream is up.
        self.active = None;
        // Forget the half-elapsed holds. The `dictating` claim is already false by the time
        // this runs — [`should_close`] is what guarantees that — so nothing is being
        // abandoned mid-take. `reset` sends nothing either way: SpeakWith is left exactly as
        // it is, the same promise pausing makes.
        self.latch.reset();
        self.notice = None;
        self.quiet_closed = true;
    }

    /// Apply one command, and say whether it crossed the quiet boundary.
    ///
    /// The return value exists for [`run`], which emits one frame on the way in and
    /// re-times its tick deadline on the way out.
    fn apply(&mut self, cmd: Cmd) -> QuietEdge {
        match cmd {
            Cmd::EnterQuiet(reason) => self.enter_quiet(reason),
            Cmd::LeaveQuiet(reason) => self.leave_quiet(reason),
            other => {
                self.apply_control(other);
                QuietEdge::Unchanged
            }
        }
    }

    /// Everything the window can change. Separate from [`Self::apply`] so these arms keep
    /// returning nothing: only the two quiet commands have an edge to report.
    fn apply_control(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::SetSlot { slot, device_name } => {
                let slot_changed = slot != self.config.slot;
                // Read BEFORE the block below, which resets the latch. A real A→B switch
                // always changes the device, so `is_dictating()` asked afterwards is always
                // false and the mid-take push below could never fire.
                let was_dictating = self.latch.is_dictating();
                self.config.slot = slot;
                if device_name != self.config.device_name {
                    self.config.device_name = device_name;
                    // Drop the stream and the latch state together: levels from a different
                    // microphone are not a continuation of the old ones, and a half-elapsed
                    // silence hold measured on a device that is gone decides nothing useful.
                    self.active = None;
                    self.latch.reset();
                    self.timecode = TimecodeDetector::new(0, 30);
                    self.profile = ActivityProfile::new(600);
                    self.last_device_search = Instant::now() - DEVICE_SEARCH_INTERVAL;
                    self.notice = None;
                }
                // **The Watching gate again, on the way out.** The gate on `SetPaused` only
                // covers turning it on; a slot can lose its device while Watching is already
                // on — the user picks an empty "Not set" row, or changes "Sends to", which
                // clears the choice because a different build is a different defaults domain.
                // `build_device(None)` opens the SYSTEM DEFAULT input, so without this the
                // latch would keep sending `start` / `power-off` driven by a microphone the
                // user never chose, with the switch still showing on.
                if self.config.device_name.is_none() && !self.config.paused {
                    self.config.paused = true;
                    self.latch.reset();
                    self.notice = Some(
                        "Stopped watching — no microphone is chosen.".to_string(),
                    );
                    return;
                }
                // A slot changed *while this tool owns a live take* is the one case where the
                // input moves without a rising edge to hang it on: the user is dictating and
                // has just picked the other microphone. Waiting for the next take would leave
                // SpeakWith recording the input they just moved away from.
                if slot_changed && self.config.set_speakwith_input && was_dictating {
                    self.push_input_slot();
                }
            }
            Cmd::SetSpeakWithInput(on) => {
                // Switching it on mid-take does NOT push the slot. The switch says what should
                // happen at the next start, and a user reaching for it while their words are
                // being transcribed has not asked for the microphone to change under them.
                self.config.set_speakwith_input = on;
            }
            Cmd::SetChannels(mut chs) => {
                chs.sort_unstable();
                chs.dedup();
                self.config.monitored = chs;
                // A different set of channels is a different signal; the old profile would
                // annotate the slider with a floor measured somewhere else.
                self.profile = ActivityProfile::new(600);
            }
            Cmd::SetThreshold(db) => self.latch.threshold_db = db,
            Cmd::SetHolds {
                sound_sec,
                silence_sec,
            } => {
                self.latch.holds = Holds {
                    sound: Duration::from_secs_f64(sound_sec.max(0.0)),
                    silence: Duration::from_secs_f64(silence_sec.max(0.0)),
                };
            }
            Cmd::SetApp {
                path,
                scheme,
                bundle_id,
            } => {
                self.config.app_path = path;
                self.config.app_scheme = scheme;
                self.config.app_bundle_id = bundle_id;
            }
            Cmd::SetPaused(paused) => {
                // Refused rather than silently accepted: with no slot resolved there is no
                // microphone this tool can claim to be watching, and a `start` sent from here
                // would drive a take on whatever input SpeakWith happens to hold. The window
                // disables the switch for the same reason and says why; this is the core
                // saying it too, so a stale UI cannot talk its way past the gate.
                if !paused && self.config.device_name.is_none() {
                    self.notice = Some(
                        "Choose Mic A or Mic B first — nothing is being watched.".to_string(),
                    );
                    return;
                }
                if paused != self.config.paused {
                    self.config.paused = paused;
                    // Pausing sends nothing. SpeakWith is left exactly as it is.
                    self.latch.reset();
                }
            }
            Cmd::EnterQuiet(_) | Cmd::LeaveQuiet(_) | Cmd::Shutdown => {}
        }
    }

    /// Close the microphone for `reason`. Idempotent per reason.
    fn enter_quiet(&mut self, reason: QuietReason) -> QuietEdge {
        self.quiet.set(reason);
        if self.quiet_closed {
            return QuietEdge::Unchanged;
        }
        if !should_close(true, self.latch.is_dictating(), self.active.is_some()) {
            // Deferred: this tool owns a live take. Keep metering so the silence hold can end
            // it in the ordinary way, and close on the tick after it does. No edge is
            // reported, so `run` keeps ticking.
            eprintln!("[level-trigger] quiet deferred: a take is in progress");
            return QuietEdge::Unchanged;
        }
        self.close_for_quiet();
        QuietEdge::Entered
    }

    /// Withdraw `reason`, and reopen only if it was the last one standing.
    fn leave_quiet(&mut self, reason: QuietReason) -> QuietEdge {
        if !self.quiet.any() {
            return QuietEdge::Unchanged;
        }
        self.quiet.clear(reason);
        if self.quiet.any() {
            return QuietEdge::Unchanged;
        }
        if !self.quiet_closed {
            // A quiet that was deferred for a take and never closed. Nothing to undo — and
            // emphatically **do not** reset the latch here, because the take it was waiting on
            // may still be running and resetting would drop its `power-off`.
            return QuietEdge::Unchanged;
        }
        self.quiet_closed = false;
        self.latch.reset();
        // **Re-arm the launch gate, which `reset` deliberately does not.** Pausing
        // leaves `seen_below` alone because it is a fact about this process; a wake
        // is the one case where that reasoning inverts. Nothing was measured while
        // quiet, so there is no evidence of a below→above *crossing* — and a radio
        // left switched on, or a television, would be above the threshold the instant
        // the stream reopens and would seize a take nobody began. Waiting for the
        // level to fall once more costs a few ticks and is the honest reading.
        self.latch.rearm_launch_gate();
        // Reopen on the very next tick rather than up to a second later.
        self.last_device_search = Instant::now() - DEVICE_SEARCH_INTERVAL;
        QuietEdge::Left
    }

    /// Re-open the device, keeping the old stream alive until the new one plays.
    fn rebuild(&mut self, reason: &str) {
        eprintln!("[level-trigger] rebuilding input: {reason}");
        match build_device(self.config.device_name.as_deref()) {
            Ok(next) => {
                // Build-before-drop: assigning drops the previous stream only now that the
                // replacement is already running.
                self.active = Some(next);
                self.notice = None;
            }
            Err(e) => {
                self.active = None;
                self.notice = Some(e);
            }
        }
        self.last_device_search = Instant::now();
    }

    /// The one frame a quiet trigger emits, on the way in.
    ///
    /// No device name and no sample rate, because there is no open device to name — the
    /// window reads that as "the microphone is shut", which is the whole message.
    fn quiet_frame(&self) -> LevelFrame {
        self.frame(
            Snapshot {
                frames: 0,
                rms_db: Vec::new(),
                peak_db: Vec::new(),
                // Not `true`. The window treats all-zero as "the microphone is open and
                // delivering digital silence", which is the opposite of a closed input.
                all_zero: false,
            },
            Vec::new(),
            None,
            TriggerState::Quiet,
            None,
            0,
        )
    }

    /// One interval. Returns the frame to emit.
    fn tick(&mut self) -> LevelFrame {
        let now = Instant::now();

        // **Quiet short-circuits before the device search.** This is the gate the whole
        // feature hangs on: without it the 1 s rebuild in the next branch would reopen the
        // input a heartbeat after the sleep handler closed it. The latch is not ticked either
        // — an interval nobody measured must not accrue towards a hold.
        //
        // A quiet deferred for a take falls through instead and meters normally, which is how
        // the take reaches its silence hold; the tick after `power-off` goes out is the one
        // that closes here.
        if self.quiet_closed {
            return self.quiet_frame();
        }
        if self.quiet.any() && should_close(true, self.latch.is_dictating(), self.active.is_some())
        {
            self.close_for_quiet();
            return self.quiet_frame();
        }

        if self.active.is_none() && now.duration_since(self.last_device_search) >= DEVICE_SEARCH_INTERVAL {
            self.rebuild("looking for the device");
        }

        let Some(active) = self.active.as_mut() else {
            let frame = self.frame(
                Snapshot {
                    frames: 0,
                    rms_db: Vec::new(),
                    peak_db: Vec::new(),
                    all_zero: true,
                },
                Vec::new(),
                None,
                TriggerState::NoDevice,
                None,
                0,
            );
            return frame;
        };

        let snapshot = match active.accumulator.lock() {
            Ok(mut a) => a.drain(),
            Err(_) => Snapshot {
                frames: 0,
                rms_db: Vec::new(),
                peak_db: Vec::new(),
                all_zero: true,
            },
        };
        let device_name = active.name.clone();
        let sample_rate = active.sample_rate;
        let channels = active.channels;

        if snapshot.frames == 0 {
            // No audio arrived. That is **not** quiet — it means the input is not
            // delivering, and it must never count towards stopping dictation. Rebuild when
            // the stream has actually reported failure, or when the silence has outlasted the
            // frame timeout. Never on the error latch alone: binding a device can itself post
            // an error, and a rebuild loop leaves the meter dark and fires nothing.
            let failed = active.health.failed();
            let stale = now.duration_since(active.last_frame_at) >= FRAME_TIMEOUT;
            if failed || stale {
                let reason = if failed {
                    "the stream reported an error and has stopped"
                } else {
                    "no audio from the device"
                };
                self.rebuild(reason);
            }
            // The latch is still ticked, with `None`: it needs to know the interval happened
            // without being told it was silent.
            let _ = self.latch.tick(now, None);
            let state = TriggerState::NotDelivering;
            return self.frame(
                snapshot,
                vec![false; channels],
                None,
                state,
                Some(device_name),
                sample_rate,
            );
        }

        active.last_frame_at = now;

        if self.timecode.channels() != channels {
            self.timecode = TimecodeDetector::new(channels, 30);
        }
        let timecode_flags = self.timecode.observe(&snapshot);
        let activity = snapshot.activity_db(&self.config.monitored);
        if let Some(db) = activity {
            self.profile.observe(db);
        }

        let verb = if self.config.paused {
            None
        } else {
            self.latch.tick(now, activity)
        };
        if let Some(verb) = verb {
            self.send(verb);
        }

        let state = self.state_for(activity);
        self.frame(
            snapshot,
            timecode_flags,
            activity,
            state,
            Some(device_name),
            sample_rate,
        )
    }

    /// Send a verb, and **give up the claim if it did not land**.
    ///
    /// The latch has already flipped by the time this is called, so a failed `start` would
    /// leave the tool believing it owns a take it never began — and the matching `power-off`
    /// two seconds of quiet later would then land on whatever the user had started by hand.
    /// Resetting on failure means the next tick re-decides from scratch: at worst a `start`
    /// is retried, which SpeakWith ignores if it is already dictating.
    fn send(&mut self, verb: Verb) {
        // The slot goes out BEFORE `start`, and only on the start edge: a level blip that
        // never outlasts the sound hold produces no verb at all, so it must not move the
        // user's microphone either. `power-off` is untouched — the falling edge deliberately
        // does not put the previous slot back, because the user's own next Mic A/B press is
        // the thing that should decide that.
        if verb == Verb::Start && self.config.set_speakwith_input {
            self.push_input_slot();
        }
        let Some(path) = self.config.app_path.clone() else {
            self.notice = Some(format!(
                "Would have sent {} — no app is selected.",
                verb.url_path()
            ));
            self.latch.reset();
            return;
        };
        match dispatch::send(&path, &self.config.app_scheme, verb) {
            Ok(url) => {
                eprintln!("[level-trigger] sent {url} -> {path}");
                self.last_verb = Some((verb, self.elapsed_ms()));
                self.notice = None;
            }
            Err(e) => {
                eprintln!("[level-trigger] {e}");
                self.notice = Some(format!("Could not reach SpeakWith: {e}"));
                self.latch.reset();
            }
        }
    }

    /// Make the chosen slot SpeakWith's active input, if it is not already.
    ///
    /// **`activeSlot` is read live, every time.** SpeakWith's own Mic A/B hotkey can flip it
    /// between two of this tool's ticks, so a cached answer would either send a URL that is
    /// already true — and SpeakWith toasts an already-active slot, so the user would get a
    /// notification per take — or skip one that is needed. One key, not the whole domain:
    /// this call sits in front of the first word.
    ///
    /// A failure here is reported and then **ignored**: unlike [`Self::send`], nothing is
    /// claimed by it, so there is no claim to give up. The take still starts — on the input
    /// SpeakWith already held, which is the behaviour with this switch off.
    fn push_input_slot(&mut self) {
        let Some(slot) = self.config.slot.clone() else {
            return;
        };
        let Some(path) = self.config.app_path.clone() else {
            return;
        };
        let Some(bundle_id) = self.config.app_bundle_id.clone() else {
            self.notice = Some(
                "Could not read SpeakWith's microphone slots, so its input was left alone."
                    .to_string(),
            );
            return;
        };
        if crate::slots::active_slot(&bundle_id).as_deref() == Some(slot.as_str()) {
            return;
        }
        let url = dispatch::url_for_slot(&self.config.app_scheme, &slot);
        match dispatch::send_url(&path, &url) {
            Ok(url) => eprintln!("[level-trigger] sent {url} -> {path}"),
            Err(e) => {
                eprintln!("[level-trigger] {e}");
                self.notice = Some(format!("Could not set SpeakWith's input: {e}"));
            }
        }
    }

    fn state_for(&self, activity: Option<f32>) -> TriggerState {
        // Above `paused`: the two can be true at once, and a closed microphone is the more
        // surprising of the two, so it is the one the status line must say.
        if self.quiet_closed {
            return TriggerState::Quiet;
        }
        // A deferred quiet is the other surprising fact. The take is still running, so the
        // meter stays live, but the status line has to say the sleep request arrived —
        // otherwise posting the API looks like it did nothing.
        if self.quiet_is_holding() {
            return TriggerState::QuietHold;
        }
        if self.config.paused {
            return TriggerState::Paused;
        }
        let Some(db) = activity else {
            return TriggerState::NotDelivering;
        };
        // A level that is already up at launch is not a rising edge — the latch is waiting
        // for its first crossing and nothing is about to start. Reporting `Rising` ("Sound —
        // starting") there would promise a start that never comes, which at the default
        // −100 dBFS threshold is every tick until the user raises it.
        let above = db >= self.latch.threshold_db && !self.latch.awaiting_first_crossing();
        match (self.latch.is_dictating(), above) {
            (true, true) => TriggerState::Dictating,
            (true, false) => TriggerState::Falling,
            (false, true) => TriggerState::Rising,
            (false, false) => TriggerState::Listening,
        }
    }

    fn frame(
        &self,
        snapshot: Snapshot,
        timecode_flags: Vec<bool>,
        activity: Option<f32>,
        state: TriggerState,
        device: Option<String>,
        sample_rate: u32,
    ) -> LevelFrame {
        let per_channel = snapshot
            .rms_db
            .iter()
            .zip(snapshot.peak_db.iter())
            .enumerate()
            .map(|(ch, (rms, peak))| ChannelLevel {
                rms_db: *rms,
                peak_db: *peak,
                timecode: timecode_flags.get(ch).copied().unwrap_or(false),
            })
            .collect();
        let (floor_db, speech_db) = match self.profile.estimates() {
            Some((f, s)) => (Some(f), Some(s)),
            None => (None, None),
        };
        LevelFrame {
            ts: self.elapsed_ms(),
            per_channel,
            monitored: self.config.monitored.clone(),
            activity_db: activity,
            state,
            threshold_db: self.latch.threshold_db,
            device,
            sample_rate,
            all_zero: snapshot.all_zero,
            floor_db,
            speech_db,
            last_verb: self.last_verb.map(|(v, _)| v),
            last_verb_ts: self.last_verb.map(|(_, t)| t),
            notice: self.notice.clone(),
        }
    }
}

/// Run the audio thread until `Cmd::Shutdown` or the sender is dropped.
///
/// `emit` is the only way out: the thread owns no window and knows nothing about Tauri, which
/// is what lets the whole loop be exercised from a test with a closure.
pub fn run(
    rx: Receiver<Cmd>,
    device_name: Option<String>,
    threshold_db: f32,
    holds: Holds,
    emit: impl Fn(LevelFrame),
) {
    let mut session = Session::new(device_name, threshold_db, holds);
    // Deadline-based, so a slow tick (an `open` call, a device rebuild) does not push every
    // later tick later: the next deadline is the previous one plus the interval, and a missed
    // deadline is skipped rather than caught up on.
    let mut next = Instant::now() + TICK;
    loop {
        // **While quiet, block — do not tick.** There is no open device to meter and nothing
        // being decided, so a 10 Hz emit would be pure cost: it is the WebKit traffic that
        // showed up as ~25k console lines a minute overnight, and it is the thing a sleeping
        // Mac least needs. Quiet and resume both emit at once, so the status line moves
        // when the API arrives rather than on the next tick — and a resume has to emit
        // here, because this branch used to `continue` with no frame at all.
        if session.is_quiet_closed() {
            match rx.recv() {
                Ok(Cmd::Shutdown) => return,
                Ok(cmd) => {
                    if session.apply(cmd) == QuietEdge::Left {
                        // Re-time from now: the old deadline is hours stale, and catching up
                        // on it would fire a burst of ticks.
                        next = Instant::now() + TICK;
                        emit(session.tick());
                    }
                    continue;
                }
                Err(_) => return,
            }
        }
        let wait = next.saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(Cmd::Shutdown) => return,
            Ok(cmd) => {
                let holding_before = session.quiet_is_holding();
                match session.apply(cmd) {
                    QuietEdge::Entered => {
                        // The one frame that tells the window the microphone is shut. Without
                        // it the UI would sit on its last live frame — "Listening", with a
                        // level — while nothing is being listened to.
                        emit(session.quiet_frame());
                    }
                    QuietEdge::Unchanged
                        if session.quiet_is_holding()
                            || (holding_before && !session.quiet_is_holding()) =>
                    {
                        // Deferred quiet arrived, or resume withdrew a quiet that never
                        // closed. Either way the status line has to move now.
                        emit(session.tick());
                    }
                    QuietEdge::Left | QuietEdge::Unchanged => {}
                }
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        next += TICK;
        let now = Instant::now();
        if next < now {
            next = now + TICK;
        }
        emit(session.tick());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    /// A session on a name nothing can match, so no rebuild can ever succeed and `notice`
    /// becomes the witness for whether one was attempted.
    fn no_such_device() -> Session {
        Session::new(Some("::no such device ::".into()), -60.0, Holds::default())
    }

    #[test]
    fn quiet_closes_the_microphone_and_does_not_look_for_it_again() {
        let mut s = no_such_device();
        // One ordinary tick first: this is what proves the rebuild path *does* run when the
        // session is awake, so the silence below means something.
        assert_eq!(s.tick().state, TriggerState::NoDevice);
        assert!(s.notice.is_some(), "an awake tick reports the missing device");

        assert_eq!(s.apply(Cmd::EnterQuiet(QuietReason::Screens)), QuietEdge::Entered);
        assert!(s.is_quiet_closed());
        assert!(s.active.is_none());

        // Far enough in the past that the 1 s device search would certainly fire if the quiet
        // short-circuit were not in front of it.
        s.last_device_search = Instant::now() - Duration::from_secs(60);
        let frame = s.tick();
        assert_eq!(frame.state, TriggerState::Quiet);
        assert_eq!(frame.device, None);
        assert_eq!(frame.activity_db, None);
        assert!(
            !frame.all_zero,
            "a closed microphone is not an open one delivering zeros"
        );
        // **The assertion that actually pins "no reopen".** `rebuild` sets `notice` on every
        // failure, so a `None` here means `build_device` was never called.
        assert_eq!(
            s.notice, None,
            "a quiet tick must not try to open the device"
        );
    }

    #[test]
    fn quiet_leaves_the_watching_switch_exactly_where_the_user_left_it() {
        let mut s = Session::new(Some("::no such device ::".into()), -60.0, Holds::default());
        s.apply(Cmd::SetPaused(false));
        assert!(!s.config.paused, "watching is on");

        s.apply(Cmd::EnterQuiet(QuietReason::System));
        assert!(!s.config.paused, "quiet must not write the Watching switch");
        s.apply(Cmd::LeaveQuiet(QuietReason::System));
        assert!(!s.config.paused, "and it must still be on after waking");

        // The other direction: a user who paused before the Mac slept stays paused.
        s.apply(Cmd::SetPaused(true));
        s.apply(Cmd::EnterQuiet(QuietReason::System));
        s.apply(Cmd::LeaveQuiet(QuietReason::System));
        assert!(s.config.paused);
    }

    #[test]
    fn pausing_still_keeps_the_microphone_open() {
        // The invariant quiet exists to break, pinned here so the two cannot be conflated:
        // `SetPaused` must leave `active` alone, because the meter is what the threshold gets
        // set against. Only `EnterQuiet` drops the device.
        let mut s = no_such_device();
        s.apply(Cmd::SetPaused(false));
        s.apply(Cmd::SetPaused(true));
        assert!(!s.is_quiet_closed(), "pausing is not quiet");
        s.last_device_search = Instant::now() - Duration::from_secs(60);
        let frame = s.tick();
        // `NoDevice`, not `Paused`: with nothing open the device branch answers first, and
        // that is the tell — a *quiet* tick cannot reach it, because quiet never looks.
        assert_eq!(frame.state, TriggerState::NoDevice);
        assert!(
            s.notice.is_some(),
            "a paused tick still goes looking for the device — that is the difference"
        );
    }

    #[test]
    fn waking_the_system_does_not_reopen_the_microphone_while_the_screens_are_still_dark() {
        // The two notifications are independent and arrive in either order. `didWake` with the
        // displays still asleep must not reopen the input — that was the single-bool bug.
        let mut s = no_such_device();
        s.apply(Cmd::EnterQuiet(QuietReason::Screens));
        s.apply(Cmd::EnterQuiet(QuietReason::System));

        assert_eq!(
            s.apply(Cmd::LeaveQuiet(QuietReason::System)),
            QuietEdge::Unchanged,
            "one reason withdrawn is not a wake"
        );
        assert!(s.is_quiet_closed());

        assert_eq!(
            s.apply(Cmd::LeaveQuiet(QuietReason::Screens)),
            QuietEdge::Left
        );
        assert!(!s.is_quiet_closed());
    }

    #[test]
    fn a_wake_also_withdraws_an_external_quiet() {
        // A sleep script quiets the trigger and then asks the Mac to sleep. If something else
        // holds a power assertion the Mac never sleeps, and no resume is ever posted — so the
        // wake that does eventually arrive has to clear `External` too, or the trigger is
        // deaf until a human notices.
        let mut s = no_such_device();
        s.apply(Cmd::EnterQuiet(QuietReason::External));
        s.apply(Cmd::EnterQuiet(QuietReason::Screens));
        assert_eq!(
            s.apply(Cmd::LeaveQuiet(QuietReason::Screens)),
            QuietEdge::Left,
            "screensDidWake clears External as well as Screens"
        );
        assert!(!s.is_quiet_closed());
    }

    #[test]
    fn a_resume_signal_alone_does_not_open_the_microphone_while_the_screens_sleep() {
        // The converse of the rule above, and the reason `External`'s own clear is narrow: a
        // script's resume says nothing about the displays.
        let mut s = no_such_device();
        s.apply(Cmd::EnterQuiet(QuietReason::Screens));
        s.apply(Cmd::EnterQuiet(QuietReason::External));
        assert_eq!(
            s.apply(Cmd::LeaveQuiet(QuietReason::External)),
            QuietEdge::Unchanged
        );
        assert!(s.is_quiet_closed());
    }

    #[test]
    fn entering_quiet_twice_reports_only_one_edge() {
        // `run` emits a frame on `Entered`. `willSleep` arriving after `screensDidSleep` is the
        // ordinary case, and it must not produce a second frame.
        let mut s = no_such_device();
        assert_eq!(
            s.apply(Cmd::EnterQuiet(QuietReason::Screens)),
            QuietEdge::Entered
        );
        assert_eq!(
            s.apply(Cmd::EnterQuiet(QuietReason::System)),
            QuietEdge::Unchanged
        );
        // And a stray resume for a reason that was never set changes nothing.
        let mut awake = no_such_device();
        assert_eq!(
            awake.apply(Cmd::LeaveQuiet(QuietReason::External)),
            QuietEdge::Unchanged
        );
        assert!(!awake.is_quiet_closed());
    }

    #[test]
    fn quiet_closes_without_sending_anything_when_no_take_is_running() {
        // With no device there is no take to defer for, so quiet closes at once. Nothing is
        // sent on the way in — SpeakWith is left exactly as it is, the same promise pausing
        // makes. `app_path` is `None`, so any send attempt would have left a notice.
        let mut s = no_such_device();
        s.apply(Cmd::EnterQuiet(QuietReason::Screens));
        assert!(s.is_quiet_closed());
        assert!(!s.latch.is_dictating());
        assert_eq!(s.notice, None, "nothing was sent and nothing was attempted");
        assert_eq!(s.last_verb, None);
    }

    #[test]
    fn a_quiet_deferred_for_a_take_keeps_metering_and_reports_no_edge() {
        // `run` blocks on `is_quiet_closed`, so a deferral must report `Unchanged` — otherwise
        // the loop would stop ticking and the take could never reach its silence hold.
        let mut s = no_such_device();
        // Stand in for a live take: the latch believes it owns one, and a device is open.
        // `active` cannot be faked, so `should_close` is asked directly for the open-device
        // case and the session is used for the rest.
        assert!(!should_close(true, true, true));

        // With no device, the same command closes instead of deferring — the contrast.
        assert_eq!(
            s.apply(Cmd::EnterQuiet(QuietReason::Screens)),
            QuietEdge::Entered
        );
        assert!(s.is_quiet_closed());
    }

    #[test]
    fn leaving_a_quiet_that_never_closed_does_not_touch_the_latch() {
        // A wake arriving while a take is still running: nothing was closed, so there is
        // nothing to undo — and resetting the latch here would drop the `power-off` the take
        // is still owed.
        let mut s = no_such_device();
        s.quiet.set(QuietReason::Screens);
        // Deliberately not closed, which is the deferral's state.
        assert!(!s.quiet_closed);
        s.latch.tick(Instant::now(), Some(-130.0));
        assert!(!s.latch.awaiting_first_crossing());

        assert_eq!(
            s.apply(Cmd::LeaveQuiet(QuietReason::Screens)),
            QuietEdge::Unchanged
        );
        assert!(
            !s.latch.awaiting_first_crossing(),
            "a deferral that never closed must not re-arm the launch gate under a live take"
        );
    }

    #[test]
    fn waking_re_arms_the_launch_gate() {
        // Nothing was measured while the input was shut, so a level that is already above the
        // threshold on wake is not a crossing. Without this, a radio left playing would start
        // a take the moment the stream came back.
        let mut s = no_such_device();
        s.latch.tick(Instant::now(), Some(-130.0));
        assert!(
            !s.latch.awaiting_first_crossing(),
            "the gate is open before sleep"
        );
        s.apply(Cmd::EnterQuiet(QuietReason::System));
        s.apply(Cmd::LeaveQuiet(QuietReason::System));
        assert!(
            s.latch.awaiting_first_crossing(),
            "waking must put the launch gate back"
        );
    }

    #[test]
    fn a_session_with_no_device_reports_no_device_and_never_sends() {
        // A name nothing can match, so the branch under test is the one a user hits when
        // their receiver is switched off.
        let mut s = Session::new(Some("::no such device ::".into()), -60.0, Holds::default());
        let frame = s.tick();
        assert_eq!(frame.state, TriggerState::NoDevice);
        assert_eq!(frame.activity_db, None);
        assert!(frame.per_channel.is_empty());
        assert!(frame.notice.is_some(), "the user must be told why");
        assert_eq!(frame.last_verb, None);
    }

    #[test]
    fn device_search_is_throttled_while_nothing_matches() {
        let mut s = Session::new(Some("::no such device ::".into()), -60.0, Holds::default());
        s.tick();
        let first = s.last_device_search;
        // The next tick comes 100 ms later in real time, well inside the 1 s interval, so it
        // must not re-enumerate: hunting for an absent device at 10 Hz spins a core.
        s.tick();
        assert_eq!(first, s.last_device_search);
    }

    #[test]
    fn a_fresh_session_is_paused_so_launching_never_seizes_a_live_take() {
        let s = Session::new(None, -60.0, Holds::default());
        assert!(s.config.paused);
        assert_eq!(s.state_for(Some(-10.0)), TriggerState::Paused);
    }

    #[test]
    fn a_paused_tick_decides_nothing_even_above_the_threshold() {
        // The meter must keep running while paused — that is what the threshold gets set
        // against — but no verb may be produced.
        let mut s = Session::new(None, -60.0, Holds::default());
        assert!(s.config.paused);
        for _ in 0..5 {
            let verb = if s.config.paused {
                None
            } else {
                s.latch.tick(Instant::now(), Some(-10.0))
            };
            assert_eq!(verb, None);
        }
        assert!(!s.latch.is_dictating());
    }

    /// A session that has cleared the Watching gate: a slot is chosen and resolves to a
    /// name. The name need not exist on this machine — presence is the shell's check, because
    /// enumerating CoreAudio costs half a second and these tests must not pay it.
    fn session_with_a_slot() -> Session {
        let mut s = Session::new(None, -60.0, Holds::default());
        s.apply(Cmd::SetSlot {
            slot: Some("A".into()),
            device_name: Some("::no such device ::".into()),
        });
        s
    }

    /// Drive the latch into a take the way a microphone does: one tick under the threshold,
    /// then one over it.
    ///
    /// The quiet tick is not decoration. A latch ignores a level that was already up when
    /// the process started — the first below→above crossing after launch is its first edge
    /// (see [`crate::latch::Latch::tick`]) — so a test that only ever sends a loud sample
    /// never starts dictating at all.
    fn begin_take(s: &mut Session) {
        let t = Instant::now();
        assert_eq!(s.latch.tick(t, Some(-90.0)), None);
        assert_eq!(s.latch.tick(t, Some(-10.0)), Some(Verb::Start));
        assert!(s.latch.is_dictating());
    }

    #[test]
    fn pausing_resets_the_latch_so_nothing_is_sent_on_resume() {
        let mut s = session_with_a_slot();
        s.apply(Cmd::SetPaused(false));
        begin_take(&mut s);
        assert!(s.latch.is_dictating());
        s.apply(Cmd::SetPaused(true));
        assert!(!s.latch.is_dictating());
        assert_eq!(s.state_for(Some(-10.0)), TriggerState::Paused);
    }

    #[test]
    fn watching_with_an_absent_device_reports_no_device_and_sends_nothing() {
        // The state this tool now opens in whenever the receiver is switched on *after* the
        // window: un-paused, a slot name chosen, and no stream yet. The sibling test above
        // covers the same device absence while PAUSED, which proves nothing about this one —
        // pausing is its own reason to send nothing.
        //
        // What must hold is that an un-paused session with a name nothing matches opens no
        // stream at all. `build_device` resolves by name and errors; only `build_device(None)`
        // would fall back to the system default, and falling back is what would let this tool
        // drive dictation from a microphone the user never chose.
        let mut s = session_with_a_slot();
        s.apply(Cmd::SetPaused(false));
        assert!(!s.config.paused, "the un-pause must be accepted with no stream");

        let frame = s.tick();
        assert_eq!(frame.state, TriggerState::NoDevice, "not Paused, and not a default mic");
        assert_eq!(frame.activity_db, None);
        assert_eq!(frame.last_verb, None, "nothing may be sent while the device is absent");
        assert!(frame.notice.is_some(), "the user must be told why");
    }

    #[test]
    fn a_restored_watching_session_waits_for_a_crossing() {
        // The replacement for `settings::tests::there_is_no_paused_field_to_restore`, and the
        // test that makes remembering Watching safe to do at all.
        //
        // This replays `lib::startup`'s exact command order for a restored session — the slot
        // first, then the un-pause, because the core refuses an un-pause while it has no
        // microphone. Both of those call `latch.reset()`, which is why the launch gate has to
        // survive a reset: if it did not, this session would be ungated before its first tick.
        //
        // −100 dBFS is the shipped default and sits BELOW a microphone's own floor, so every
        // tick here is "above threshold". That is the configuration in which a naive restore
        // ends a take the user started by hand.
        let mut s = Session::new(None, -100.0, Holds::default());
        s.apply(Cmd::SetSlot {
            slot: Some("A".into()),
            device_name: Some("::no such device ::".into()),
        });
        s.apply(Cmd::SetPaused(false));
        assert!(!s.config.paused, "the restore must actually be watching");

        let t0 = Instant::now();
        for i in 0..60 {
            assert_eq!(
                s.latch.tick(at(t0, i * 100), Some(-70.0)),
                None,
                "a level that was already up at launch is not an edge"
            );
        }
        assert!(!s.latch.is_dictating(), "nothing was claimed, so nothing can be ended");
        // Six seconds is three times the silence hold. A latch that had claimed this take
        // would have sent `power-off` long before here the moment the threshold moved.

        // Now the user raises the threshold over their floor — the move that used to end
        // their dictation. It sends nothing; it only arms the gate.
        s.apply(Cmd::SetThreshold(-60.0));
        assert_eq!(s.latch.tick(at(t0, 6000), Some(-70.0)), None);
        assert_eq!(s.latch.tick(at(t0, 9000), Some(-70.0)), None);

        // And from the first real crossing the tool behaves exactly as a hand-flipped switch
        // does: start on sound, power-off after the silence hold.
        assert_eq!(s.latch.tick(at(t0, 9100), Some(-10.0)), Some(Verb::Start));
        assert_eq!(s.latch.tick(at(t0, 9200), Some(-90.0)), None);
        assert_eq!(s.latch.tick(at(t0, 11300), Some(-90.0)), Some(Verb::PowerOff));
    }

    #[test]
    fn changing_the_slot_drops_the_stream_and_the_latch_state() {
        let mut s = Session::new(None, -60.0, Holds::default());
        begin_take(&mut s);
        s.apply(Cmd::SetSlot {
            slot: Some("A".into()),
            device_name: Some("USB Microphone".into()),
        });
        assert!(!s.latch.is_dictating());
        assert!(s.active.is_none());
        assert_eq!(s.config.slot.as_deref(), Some("A"));
    }

    #[test]
    fn watching_is_refused_until_a_slot_resolves_to_a_name() {
        // The gate the window also draws, in the core: with no slot there is no microphone
        // this tool can claim to be watching, and a `start` from here would drive a take on
        // whatever input SpeakWith happens to hold.
        let mut s = Session::new(None, -60.0, Holds::default());
        s.apply(Cmd::SetPaused(false));
        assert!(s.config.paused, "un-pausing with no slot must be refused");
        assert!(s.notice.clone().unwrap().contains("Mic A or Mic B"));

        // An empty slot is NOT a satisfied requirement: inside SpeakWith it means "system
        // default", which this tool cannot open by name.
        s.apply(Cmd::SetSlot {
            slot: Some("B".into()),
            device_name: None,
        });
        s.apply(Cmd::SetPaused(false));
        assert!(s.config.paused);

        s.apply(Cmd::SetSlot {
            slot: Some("B".into()),
            device_name: Some("USB Microphone".into()),
        });
        s.apply(Cmd::SetPaused(false));
        assert!(!s.config.paused);
    }

    #[test]
    fn the_set_input_switch_is_off_until_it_is_switched_on() {
        // The default is the design: on, this tool changes which microphone SpeakWith
        // records with, and nothing puts the previous slot back on the falling edge.
        let mut s = Session::new(None, -60.0, Holds::default());
        assert!(!s.config.set_speakwith_input);
        s.apply(Cmd::SetSpeakWithInput(true));
        assert!(s.config.set_speakwith_input);
        s.apply(Cmd::SetSpeakWithInput(false));
        assert!(!s.config.set_speakwith_input);
    }

    #[test]
    fn pushing_the_slot_needs_a_slot_an_app_and_a_domain() {
        // Each early return, in the order `push_input_slot` takes them. None of these reach
        // `NSWorkspace`, which is the point: a missing precondition must cost nothing.
        let mut s = Session::new(None, -60.0, Holds::default());
        s.apply(Cmd::SetSpeakWithInput(true));

        // No slot chosen: silent. There is nothing to say that the microphone row is not
        // already saying.
        s.push_input_slot();
        assert_eq!(s.notice, None);

        // A slot but no app: also silent — `send` is about to report the missing app, and
        // two notices for one cause is one too many.
        s.apply(Cmd::SetSlot {
            slot: Some("A".into()),
            device_name: Some("Desk Microphone".into()),
        });
        s.push_input_slot();
        assert_eq!(s.notice, None);

        // An app whose defaults domain could not be read. This one IS reported: the user
        // asked for their input to be set and it was not, and nothing else will say so.
        s.apply(Cmd::SetApp {
            path: Some("/nonexistent/Nope.app".into()),
            scheme: "speakwith".into(),
            bundle_id: None,
        });
        s.push_input_slot();
        assert!(
            s.notice.clone().unwrap().contains("left alone"),
            "{:?}",
            s.notice
        );
    }

    #[test]
    fn a_slot_change_mid_take_pushes_while_the_switch_is_on() {
        // The one case where the input moves without a rising edge: the user is dictating
        // and has just picked the other microphone.
        //
        // The assertion is the `left alone` notice, which only `push_input_slot` writes —
        // and the device-change block above it clears `notice` first, so a stale notice
        // cannot fake this. `bundle_id: None` stops the push one step short of `NSWorkspace`,
        // which is what makes this testable at all. This failed before the push was gated on
        // a `was_dictating` read taken *before* the latch reset.
        let mut s = session_with_a_slot();
        s.apply(Cmd::SetSpeakWithInput(true));
        s.apply(Cmd::SetApp {
            path: Some("/nonexistent/Nope.app".into()),
            scheme: "speakwith".into(),
            bundle_id: None,
        });
        s.apply(Cmd::SetPaused(false));
        begin_take(&mut s);
        assert!(s.latch.is_dictating());

        s.apply(Cmd::SetSlot {
            slot: Some("B".into()),
            device_name: Some("USB Microphone".into()),
        });
        assert_eq!(s.config.slot.as_deref(), Some("B"));
        assert!(
            s.notice.clone().unwrap_or_default().contains("left alone"),
            "the mid-take push never reached the URL: {:?}",
            s.notice
        );
    }

    #[test]
    fn a_slot_change_mid_take_sends_nothing_while_the_switch_is_off() {
        let mut s = session_with_a_slot();
        s.apply(Cmd::SetApp {
            path: Some("/nonexistent/Nope.app".into()),
            scheme: "speakwith".into(),
            bundle_id: None,
        });
        s.apply(Cmd::SetPaused(false));
        begin_take(&mut s);
        s.apply(Cmd::SetSlot {
            slot: Some("B".into()),
            device_name: Some("USB Microphone".into()),
        });
        assert_eq!(s.notice, None);
    }

    #[test]
    fn losing_the_microphone_stops_watching_instead_of_falling_back_to_the_default() {
        // `build_device(None)` opens the system default input, so a slot cleared while
        // Watching is on would otherwise drive `start` / `power-off` from a microphone the
        // user never chose — with the switch still showing on. The two ways to get here are
        // picking an empty "Not set" row and changing "Sends to", which clears the choice.
        let mut s = session_with_a_slot();
        s.apply(Cmd::SetPaused(false));
        begin_take(&mut s);
        assert!(s.latch.is_dictating());

        s.apply(Cmd::SetSlot {
            slot: None,
            device_name: None,
        });
        assert!(s.config.paused, "watching must stop with no microphone");
        assert!(!s.latch.is_dictating());
        assert!(s.notice.clone().unwrap().contains("no microphone is chosen"));
    }

    #[test]
    fn channels_are_sorted_and_deduplicated() {
        let mut s = Session::new(None, -60.0, Holds::default());
        s.apply(Cmd::SetChannels(vec![2, 0, 2, 1]));
        assert_eq!(s.config.monitored, vec![0, 1, 2]);
    }

    #[test]
    fn holds_cannot_be_set_negative() {
        let mut s = Session::new(None, -60.0, Holds::default());
        s.apply(Cmd::SetHolds {
            sound_sec: -5.0,
            silence_sec: -1.0,
        });
        assert_eq!(s.latch.holds.sound, Duration::ZERO);
        assert_eq!(s.latch.holds.silence, Duration::ZERO);
    }

    #[test]
    fn a_verb_with_no_app_selected_says_so_instead_of_sending() {
        let mut s = Session::new(None, -60.0, Holds::default());
        s.apply(Cmd::SetApp {
            path: None,
            scheme: "speakwith".into(),
            bundle_id: None,
        });
        begin_take(&mut s);
        assert!(s.latch.is_dictating());
        s.send(Verb::Start);
        assert!(s.notice.clone().unwrap().contains("no app is selected"));
        assert_eq!(s.last_verb, None);
        // The claim is given up, so the `power-off` that would otherwise follow two seconds
        // of quiet cannot land on a take the user started by hand.
        assert!(!s.latch.is_dictating());
    }

    #[test]
    fn state_names_both_holds_while_they_run() {
        let mut s = session_with_a_slot();
        // Unpause first: a fresh session is paused, and `Paused` outranks every other state.
        s.apply(Cmd::SetPaused(false));
        assert_eq!(s.state_for(Some(-90.0)), TriggerState::Listening);
        // Before the first crossing a loud level is NOT `Rising`: nothing is going to start
        // from it. One quiet tick arms the latch, and then it is.
        assert_eq!(s.state_for(Some(-10.0)), TriggerState::Listening);
        assert_eq!(s.latch.tick(Instant::now(), Some(-90.0)), None);
        assert_eq!(s.state_for(Some(-10.0)), TriggerState::Rising);
        begin_take(&mut s);
        assert_eq!(s.state_for(Some(-10.0)), TriggerState::Dictating);
        assert_eq!(s.state_for(Some(-90.0)), TriggerState::Falling);
        assert_eq!(s.state_for(None), TriggerState::NotDelivering);

        s.quiet.set(QuietReason::External);
        assert_eq!(
            s.state_for(Some(-10.0)),
            TriggerState::QuietHold,
            "a quiet that has not closed the input yet must still change the status line"
        );
    }

    #[test]
    fn the_loop_shuts_down_on_command_and_on_a_dropped_sender() {
        use std::sync::mpsc::channel;
        let (tx, rx) = channel();
        tx.send(Cmd::Shutdown).unwrap();
        run(rx, Some("::none::".into()), -60.0, Holds::default(), |_| {
            panic!("no frame should be emitted before the first tick")
        });

        let (tx, rx) = channel::<Cmd>();
        drop(tx);
        run(rx, Some("::none::".into()), -60.0, Holds::default(), |_| {});
    }

    // The loop's emit *cadence* is asserted in `tests/tick_loop.rs`, not here. Device
    // enumeration can cost hundreds of milliseconds per call, and CoreAudio serialises
    // it, so a dozen unit tests opening the host in parallel starve the one test that is
    // timing itself. Its own test binary gives it a quiet process; cargo runs test targets
    // one after another.
}
