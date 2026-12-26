/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! Opening the input: which device, what stream, and how its failure is reported.
//!
//! This is the only module that talks to cpal. It resolves a saved device name to a
//! `cpal::Device`, builds and starts the input stream, and hands [`crate::audio`] an
//! `ActiveDevice` — the stream plus the accumulator its callback fills. When and whether to
//! (re)open is not decided here; that is `audio::Session::tick`.
//!
//! `cpal::Stream` is `!Send`, so `build_device` must be called on the thread that will also
//! drop the result: the audio thread. Enumeration ([`input_device_names`]) is `Send` and is
//! called from Tauri commands directly.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, Sample, SampleFormat, Stream, StreamConfig};

use crate::meter::Accumulator;

/// Set by cpal's error callback when a stream fails.
///
/// One latch per stream, **never** shared across a rebuild: a dead stream's disconnect
/// manager can fire after its replacement is already installed, and a shared latch would turn
/// that stale report into a spurious rebuild of a perfectly healthy device.
#[derive(Debug, Default)]
pub(crate) struct StreamHealth(AtomicBool);

impl StreamHealth {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicBool::new(false)))
    }

    fn fail(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub(crate) fn failed(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Everything the thread owns that depends on the currently open device.
pub(crate) struct ActiveDevice {
    /// Dropped to close the device. Never moved off this thread.
    _stream: Stream,
    pub(crate) accumulator: Arc<Mutex<Accumulator>>,
    pub(crate) health: Arc<StreamHealth>,
    pub(crate) name: String,
    pub(crate) channels: usize,
    pub(crate) sample_rate: u32,
    pub(crate) last_frame_at: Instant,
}

/// Input device names, sorted. Device enumeration is `Send`, so this is callable from a Tauri
/// command directly — only `Stream` is pinned to the audio thread.
// `DeviceTrait::name` is deprecated in the vendored cpal in favour of `description()` /
// `id()`. Kept deliberately: the name is the only identifier a user can read, type and
// recognise, and it is what SpeakWith saved into the slot. A stable `id()` would be the
// right key for a saved selection — a follow-up, not a silent substitution here.
#[allow(deprecated)]
pub fn input_device_names() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    let mut names: Vec<String> = devices.filter_map(|d| d.name().ok()).collect();
    names.sort();
    names.dedup();
    names
}

/// Does a configured name identify this device?
///
/// **Exact, after trimming and case-folding — and this changed when the microphone menu
/// became SpeakWith's two saved slots.** While the user typed the name, substring matching
/// was the kinder rule: a receiver reporting a short name in one firmware and a longer
/// branded name in the next would otherwise stop matching silently. Now the name is not
/// typed at all — it is the string SpeakWith saved from its own CoreAudio enumeration, so
/// it is already that device's own spelling, and substring has only downside: a short
/// saved name is one unplug away from a `rebuild` binding a longer, different input and
/// metering it under the chosen slot's label.
pub fn device_name_matches(configured: &str, reported: &str) -> bool {
    let c = configured.trim().to_lowercase();
    if c.is_empty() {
        return false;
    }
    reported.trim().to_lowercase() == c
}

#[allow(deprecated)] // See the note on `input_device_names`.
fn resolve_device(configured: Option<&str>) -> Option<Device> {
    let host = cpal::default_host();
    match configured {
        Some(name) => host
            .input_devices()
            .ok()?
            // `find`, not the old shortest-name tie-break over every match: with
            // `device_name_matches` now exact, every candidate reports the same name, so
            // there is nothing left to prefer between them.
            .find(|d| d.name().map(|n| device_name_matches(name, &n)).unwrap_or(false)),
        None => host.default_input_device(),
    }
}

/// Build and start a stream for `configured`, or say why not.
///
/// Builds and `play()`s the new stream **before** its caller drops the old one: a device with
/// a single-client driver is otherwise released and re-acquired, and the gap is audible to
/// anything else listening.
#[allow(deprecated)] // See the note on `input_device_names`.
pub(crate) fn build_device(configured: Option<&str>) -> Result<ActiveDevice, String> {
    let device = resolve_device(configured).ok_or_else(|| match configured {
        Some(name) => format!("No input device matches '{name}'."),
        None => "No default input device.".to_string(),
    })?;
    let name = device.name().map_err(|e| e.to_string())?;
    let supported = device
        .default_input_config()
        .map_err(|e| format!("default_input_config: {e}"))?;
    let channels = supported.channels() as usize;
    let sample_rate = supported.sample_rate();
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();

    let accumulator = Arc::new(Mutex::new(Accumulator::new(channels)));
    let health = StreamHealth::new();

    let stream = match sample_format {
        SampleFormat::F32 => build_stream::<f32>(&device, &config, &accumulator, &health),
        SampleFormat::I16 => build_stream::<i16>(&device, &config, &accumulator, &health),
        SampleFormat::U16 => build_stream::<u16>(&device, &config, &accumulator, &health),
        other => Err(format!("Unsupported sample format '{other:?}'.")),
    }?;
    stream.play().map_err(|e| format!("play stream: {e}"))?;

    Ok(ActiveDevice {
        _stream: stream,
        accumulator,
        health,
        name,
        channels,
        sample_rate,
        last_frame_at: Instant::now(),
    })
}

fn build_stream<T>(
    device: &Device,
    config: &StreamConfig,
    accumulator: &Arc<Mutex<Accumulator>>,
    health: &Arc<StreamHealth>,
) -> Result<Stream, String>
where
    T: Sample + cpal::SizedSample,
    f32: FromSample<T>,
{
    let acc = Arc::clone(accumulator);
    // Scratch buffer owned by the callback, grown once and reused. No allocation on the
    // audio thread after the first buffer: this tool exists to notice dropouts, so causing
    // one would be self-defeating.
    let mut scratch: Vec<f32> = Vec::new();
    let hl = Arc::clone(health);
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                scratch.clear();
                scratch.reserve(data.len());
                for s in data {
                    // `to_sample`, **not** `Into<f32>`. std's `i16 -> f32` is the numeric
                    // conversion, so a full-scale `i16` would arrive as 32767.0 and every
                    // level would read about +90 dBFS, pinning the latch above any
                    // threshold forever. cpal's `Sample` conversion normalises to -1.0..=1.0,
                    // which is what the dB maths assumes. Easy to miss on a machine where
                    // CoreAudio delivers F32 — and that is exactly why it would survive testing.
                    scratch.push(s.to_sample::<f32>());
                }
                if let Ok(mut a) = acc.lock() {
                    a.accumulate(&scratch);
                }
            },
            move |err| {
                // Latch, do not log-and-forget: the drain loop reads this to decide whether
                // the stream has actually stopped. Binding a device can itself post an error,
                // so the latch alone never triggers a rebuild — see `Session::tick`.
                eprintln!("[level-trigger] stream error: {err}");
                hl.fail();
            },
            None,
        )
        .map_err(|e| format!("build_input_stream: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_matching_is_exact_after_trimming_and_case_folding() {
        assert!(device_name_matches("USB Microphone", "USB Microphone"));
        assert!(device_name_matches("usb microphone", "USB Microphone"));
        assert!(device_name_matches("  USB Microphone  ", "USB Microphone"));
        // No longer substring. The name comes from SpeakWith's saved slot, which is the
        // device's own spelling — and a partial match is how a slot ends up metering a
        // different input after an unplug and rebuild.
        assert!(!device_name_matches("usb micro", "USB Microphone"));
        assert!(!device_name_matches("USB Microphone", "Brand USB Microphone"));
        assert!(!device_name_matches("Other Mic", "USB Microphone"));
        // An empty name must not match everything — that would silently bind the first
        // device in the list while the UI shows a blank field.
        assert!(!device_name_matches("", "USB Microphone"));
        assert!(!device_name_matches("   ", "USB Microphone"));
    }
}
