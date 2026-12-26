/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! Per-channel level measurement — the pure half, with no cpal and no threads in it.
//!
//! The sample layout differs from an AVAudioEngine capture: AVAudioEngine
//! hands out `floatChannelData`, one contiguous buffer per channel, while cpal hands out a
//! single **interleaved** slice (`ch0, ch1, ch0, ch1, …`). Everything per-channel here
//! therefore strides by the channel count rather than indexing a per-channel pointer, and
//! `interleaved_frame_count` is the only place that division lives.

use std::collections::VecDeque;

/// The floor every level is clamped to. −120 dBFS is digital silence for this meter.
pub const DB_FLOOR: f32 = -120.0;

/// Amplitude (0.0…1.0) to dBFS, clamped at [`DB_FLOOR`].
///
/// Digital silence is `-120`, not `-inf`: an `-inf` would serialize to JSON as `null` and
/// render as an empty meter rather than a silent one.
pub fn db_from_amplitude(amplitude: f32) -> f32 {
    if amplitude <= 0.0 {
        DB_FLOOR
    } else {
        (20.0 * amplitude.log10()).max(DB_FLOOR)
    }
}

/// How many whole frames an interleaved slice holds. A trailing partial frame is not a
/// frame: cpal does not produce one, and counting it would divide the sum of squares by a
/// frame that only some channels contributed to.
pub fn interleaved_frame_count(samples: usize, channels: usize) -> usize {
    if channels == 0 { 0 } else { samples / channels }
}

/// What one channel measured over one tick.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct ChannelLevel {
    pub rms_db: f32,
    pub peak_db: f32,
    /// True when this channel is loud and barely moving — the signature of timecode, not of
    /// a voice. Decided by [`TimecodeDetector`], not by this tick alone.
    pub timecode: bool,
}

/// Running sums written by the audio callback and drained by the tick.
///
/// Allocation-free once constructed: the callback only adds into vectors that already have
/// their final length, because allocating on a real-time audio thread is what produces the
/// dropout this whole tool is supposed to notice.
#[derive(Debug)]
pub struct Accumulator {
    channels: usize,
    frames: u64,
    sum_sq: Vec<f32>,
    peak: Vec<f32>,
}

impl Accumulator {
    pub fn new(channels: usize) -> Self {
        Self {
            channels,
            frames: 0,
            sum_sq: vec![0.0; channels],
            peak: vec![0.0; channels],
        }
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Fold one interleaved buffer in. Called from the cpal input callback.
    pub fn accumulate(&mut self, data: &[f32]) {
        if self.channels == 0 {
            return;
        }
        for (i, sample) in data.iter().enumerate() {
            // The interleaved stride. `i % channels` is the channel this sample belongs to,
            // and it stays correct even if the host hands over a partial trailing frame —
            // only `frames` must ignore that, which it does.
            let ch = i % self.channels;
            let v = *sample;
            self.sum_sq[ch] += v * v;
            let a = v.abs();
            if a > self.peak[ch] {
                self.peak[ch] = a;
            }
        }
        self.frames += interleaved_frame_count(data.len(), self.channels) as u64;
    }

    /// Take the interval's measurement and reset for the next one.
    ///
    /// `frames == 0` is returned as-is rather than smoothed over, because the caller has to
    /// tell "quiet" from "this device has stopped delivering" and that count is the only
    /// evidence of the difference.
    pub fn drain(&mut self) -> Snapshot {
        let frames = self.frames;
        let mut rms_db = vec![DB_FLOOR; self.channels];
        let mut peak_db = vec![DB_FLOOR; self.channels];
        let mut all_zero = true;
        if frames > 0 {
            for ch in 0..self.channels {
                rms_db[ch] = db_from_amplitude((self.sum_sq[ch] / frames as f32).sqrt());
                peak_db[ch] = db_from_amplitude(self.peak[ch]);
                if self.peak[ch] != 0.0 {
                    all_zero = false;
                }
            }
        }
        self.frames = 0;
        for v in &mut self.sum_sq {
            *v = 0.0;
        }
        for v in &mut self.peak {
            *v = 0.0;
        }
        Snapshot {
            frames,
            rms_db,
            peak_db,
            all_zero,
        }
    }
}

/// One tick's worth of per-channel levels.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Frames that arrived in the interval. **Zero is not silence** — it means the device
    /// delivered nothing, which must never
    /// count towards stopping dictation.
    pub frames: u64,
    pub rms_db: Vec<f32>,
    pub peak_db: Vec<f32>,
    /// Every monitored sample was exactly `0.0`: a connected device sending digital silence,
    /// which reads differently to a user than a quiet room.
    pub all_zero: bool,
}

impl Snapshot {
    /// The single number the trigger compares against the threshold: the loudest of RMS and
    /// peak across the **monitored** channels only. Channels the user did not tick are shown
    /// in the meter and ignored here — that exclusion is the whole reason a receiver that
    /// sends timecode on its own channel can be used at all.
    pub fn activity_db(&self, monitored: &[usize]) -> Option<f32> {
        if self.frames == 0 {
            return None;
        }
        let live: Vec<usize> = monitored
            .iter()
            .copied()
            .filter(|ch| *ch < self.rms_db.len())
            .collect();
        if live.is_empty() {
            return None;
        }
        let mut best = DB_FLOOR;
        for ch in live {
            best = best.max(self.rms_db[ch]).max(self.peak_db[ch]);
        }
        Some(best)
    }
}

/// Flags a channel that is loud and unchanging.
///
/// Timecode is the central fact about some radio receivers: one channel can carry a
/// continuous loud tone that would hold any threshold satisfied forever. A
/// user who monitors it never gets dictation to stop, and nothing on screen explains why — so
/// the core names the channel rather than leaving the reader to infer it from a flat bar.
///
/// "Loud and unchanging" is deliberately conservative: speech is loud too, but speech moves
/// tens of dB inside three seconds, so the spread test is what separates them.
#[derive(Debug)]
pub struct TimecodeDetector {
    window: Vec<VecDeque<f32>>,
    capacity: usize,
    loud_floor_db: f32,
    max_spread_db: f32,
}

impl TimecodeDetector {
    /// `window_ticks` at 10 Hz: 30 is three seconds, long enough that a held vowel does not
    /// look constant and short enough that the flag appears while the user is still looking.
    pub fn new(channels: usize, window_ticks: usize) -> Self {
        Self {
            window: (0..channels).map(|_| VecDeque::new()).collect(),
            capacity: window_ticks.max(2),
            loud_floor_db: -30.0,
            max_spread_db: 3.0,
        }
    }

    pub fn channels(&self) -> usize {
        self.window.len()
    }

    /// Fold in a tick and answer, per channel, "is this timecode?". A dead interval
    /// (`frames == 0`) is skipped rather than recorded as quiet, for the same reason the
    /// latch skips it: it is an absence of evidence, not evidence of silence.
    pub fn observe(&mut self, snapshot: &Snapshot) -> Vec<bool> {
        if snapshot.frames > 0 {
            for (ch, w) in self.window.iter_mut().enumerate() {
                if let Some(db) = snapshot.rms_db.get(ch) {
                    w.push_back(*db);
                    while w.len() > self.capacity {
                        w.pop_front();
                    }
                }
            }
        }
        self.window
            .iter()
            .map(|w| {
                if w.len() < self.capacity {
                    return false;
                }
                let min = w.iter().copied().fold(f32::INFINITY, f32::min);
                let max = w.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                min >= self.loud_floor_db && (max - min) <= self.max_spread_db
            })
            .collect()
    }
}

/// Keeps the two numbers that make the threshold choosable without reading the README: how
/// quiet this microphone actually is, and how loud it goes when the user speaks.
///
/// A percentile over a sliding minute, not a running min/max: one door slam would pin a max
/// forever, and one dead interval would pin a min.
#[derive(Debug)]
pub struct ActivityProfile {
    samples: VecDeque<f32>,
    capacity: usize,
}

impl ActivityProfile {
    pub fn new(window_ticks: usize) -> Self {
        Self {
            samples: VecDeque::new(),
            capacity: window_ticks.max(10),
        }
    }

    pub fn observe(&mut self, activity_db: f32) {
        self.samples.push_back(activity_db);
        while self.samples.len() > self.capacity {
            self.samples.pop_front();
        }
    }

    /// `(floor, speech)` — the 10th and 90th percentile of the last window, or `None` until
    /// there is enough to be worth printing. Showing a floor derived from four ticks would
    /// be worse than showing none.
    pub fn estimates(&self) -> Option<(f32, f32)> {
        if self.samples.len() < 20 {
            return None;
        }
        let mut sorted: Vec<f32> = self.samples.iter().copied().collect();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        Some((percentile(&sorted, 0.10), percentile(&sorted, 0.90)))
    }
}

fn percentile(sorted: &[f32], p: f32) -> f32 {
    if sorted.is_empty() {
        return DB_FLOOR;
    }
    let idx = ((sorted.len() - 1) as f32 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 0.05, "{a} != {b}");
    }

    #[test]
    fn full_scale_is_zero_db_and_silence_is_the_floor() {
        approx(db_from_amplitude(1.0), 0.0);
        approx(db_from_amplitude(0.5), -6.02);
        approx(db_from_amplitude(0.1), -20.0);
        assert_eq!(db_from_amplitude(0.0), DB_FLOOR);
        // Clamped, never -inf: the wire shape is a number.
        assert_eq!(db_from_amplitude(1e-30), DB_FLOOR);
    }

    #[test]
    fn frame_count_ignores_a_partial_trailing_frame() {
        assert_eq!(interleaved_frame_count(8, 2), 4);
        assert_eq!(interleaved_frame_count(9, 2), 4);
        assert_eq!(interleaved_frame_count(0, 2), 0);
        assert_eq!(interleaved_frame_count(4, 0), 0);
    }

    #[test]
    fn interleaved_split_keeps_the_channels_apart() {
        // ch0 is full-scale square, ch1 is half-scale. If the stride were wrong the two
        // would average together and both would read about -3.5 dB.
        let mut acc = Accumulator::new(2);
        acc.accumulate(&[1.0, 0.5, -1.0, -0.5, 1.0, 0.5, -1.0, -0.5]);
        let snap = acc.drain();
        assert_eq!(snap.frames, 4);
        approx(snap.rms_db[0], 0.0);
        approx(snap.peak_db[0], 0.0);
        approx(snap.rms_db[1], -6.02);
        approx(snap.peak_db[1], -6.02);
        assert!(!snap.all_zero);
    }

    #[test]
    fn rms_is_lower_than_peak_for_a_sine_like_signal() {
        let mut acc = Accumulator::new(1);
        let samples: Vec<f32> = (0..1000)
            .map(|i| (i as f32 * std::f32::consts::TAU / 100.0).sin())
            .collect();
        acc.accumulate(&samples);
        let snap = acc.drain();
        // A sine's RMS is 1/sqrt(2) of its peak: -3.01 dB.
        approx(snap.peak_db[0], 0.0);
        approx(snap.rms_db[0], -3.01);
    }

    #[test]
    fn draining_resets_so_the_next_tick_starts_clean() {
        let mut acc = Accumulator::new(2);
        acc.accumulate(&[1.0, 1.0]);
        let _ = acc.drain();
        let snap = acc.drain();
        assert_eq!(snap.frames, 0);
        assert_eq!(snap.rms_db, vec![DB_FLOOR, DB_FLOOR]);
        assert!(snap.all_zero);
    }

    #[test]
    fn digital_silence_reads_as_all_zero_but_still_has_frames() {
        let mut acc = Accumulator::new(2);
        acc.accumulate(&[0.0, 0.0, 0.0, 0.0]);
        let snap = acc.drain();
        assert_eq!(snap.frames, 2);
        assert!(snap.all_zero);
        // Frames arrived, so this is silence rather than a dead device: the latch must get a
        // number, not `None`.
        assert_eq!(snap.activity_db(&[0]), Some(DB_FLOOR));
    }

    #[test]
    fn activity_uses_only_the_monitored_channels() {
        let mut acc = Accumulator::new(2);
        // ch0 quiet voice channel, ch1 a full-scale timecode tone.
        acc.accumulate(&[0.01, 1.0, -0.01, -1.0]);
        let snap = acc.drain();
        let voice_only = snap.activity_db(&[0]).unwrap();
        let both = snap.activity_db(&[0, 1]).unwrap();
        approx(voice_only, -40.0);
        approx(both, 0.0);
        // Monitoring the timecode channel is exactly what pins activity at the top forever.
        assert!(both > voice_only + 30.0);
    }

    #[test]
    fn activity_is_none_when_no_frames_arrived() {
        let mut acc = Accumulator::new(2);
        let snap = acc.drain();
        assert_eq!(snap.activity_db(&[0]), None);
    }

    #[test]
    fn activity_is_none_when_nothing_is_monitored() {
        let mut acc = Accumulator::new(2);
        acc.accumulate(&[0.5, 0.5]);
        let snap = acc.drain();
        assert_eq!(snap.activity_db(&[]), None);
        // An out-of-range channel is dropped, not panicked on: the channel count changes
        // under the UI whenever the device is swapped.
        assert_eq!(snap.activity_db(&[7]), None);
    }

    #[test]
    fn timecode_flags_the_constant_loud_channel_only() {
        let mut det = TimecodeDetector::new(2, 5);
        let mut flags = vec![false, false];
        for i in 0..10 {
            // ch0: speech, swinging 40 dB. ch1: a steady -1.2 dBFS tone.
            let speech = if i % 2 == 0 { -55.0 } else { -15.0 };
            let snap = Snapshot {
                frames: 480,
                rms_db: vec![speech, -1.2],
                peak_db: vec![speech + 3.0, -1.0],
                all_zero: false,
            };
            flags = det.observe(&snap);
        }
        assert!(!flags[0], "speech must not be called timecode");
        assert!(flags[1], "a constant loud channel is timecode");
    }

    #[test]
    fn timecode_is_not_claimed_from_a_constant_quiet_channel() {
        // An unplugged input is constant too. Constant AND loud is the signature; constant
        // alone would flag every silent channel in the list.
        let mut det = TimecodeDetector::new(1, 4);
        let mut flags = vec![false];
        for _ in 0..8 {
            let snap = Snapshot {
                frames: 480,
                rms_db: vec![-90.0],
                peak_db: vec![-88.0],
                all_zero: false,
            };
            flags = det.observe(&snap);
        }
        assert!(!flags[0]);
    }

    #[test]
    fn timecode_needs_a_full_window_before_it_claims_anything() {
        let mut det = TimecodeDetector::new(1, 30);
        let snap = Snapshot {
            frames: 480,
            rms_db: vec![-1.2],
            peak_db: vec![-1.0],
            all_zero: false,
        };
        assert_eq!(det.observe(&snap), vec![false]);
    }

    #[test]
    fn timecode_window_ignores_dead_intervals() {
        let mut det = TimecodeDetector::new(1, 3);
        let dead = Snapshot {
            frames: 0,
            rms_db: vec![DB_FLOOR],
            peak_db: vec![DB_FLOOR],
            all_zero: true,
        };
        let tone = Snapshot {
            frames: 480,
            rms_db: vec![-1.2],
            peak_db: vec![-1.0],
            all_zero: false,
        };
        for _ in 0..3 {
            det.observe(&tone);
            // A dead interval between tone ticks must neither reset nor dilute the window;
            // if it were recorded as -120 the spread test would read the tone as varying.
            det.observe(&dead);
        }
        assert_eq!(det.observe(&tone), vec![true]);
    }

    #[test]
    fn profile_reports_the_floor_and_the_speech_level() {
        let mut p = ActivityProfile::new(100);
        assert_eq!(p.estimates(), None);
        for _ in 0..50 {
            p.observe(-75.0);
        }
        for _ in 0..50 {
            p.observe(-35.0);
        }
        let (floor, speech) = p.estimates().unwrap();
        approx(floor, -75.0);
        approx(speech, -35.0);
    }

    #[test]
    fn profile_window_slides_so_an_old_room_is_forgotten() {
        let mut p = ActivityProfile::new(20);
        for _ in 0..20 {
            p.observe(-20.0);
        }
        for _ in 0..20 {
            p.observe(-70.0);
        }
        let (floor, speech) = p.estimates().unwrap();
        approx(floor, -70.0);
        approx(speech, -70.0);
    }
}
