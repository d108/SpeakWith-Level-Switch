/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! The audio loop's emit cadence, in its own test binary.
//!
//! **Why not a unit test.** Enumerating CoreAudio inputs can cost hundreds of milliseconds
//! per call, and CoreAudio serialises those calls, so the
//! library's other tests — several of which open the host — starve any test that times
//! itself. Cargo runs test *targets* sequentially, so a file of its own is a quiet process.
//!
//! What is asserted is the property the UI depends on: the loop keeps producing frames at
//! roughly the tick rate even with **no device present**, so the window shows a live "no
//! device" state instead of going dark. A missing receiver is the ordinary case for this
//! tool, not an edge one.

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use level_trigger_lib::audio::{Cmd, TriggerState, run};
use level_trigger_lib::latch::Holds;

#[test]
fn the_loop_keeps_emitting_frames_while_no_device_matches() {
    let (tx, rx) = channel();
    let start = Instant::now();
    let (frames_tx, frames_rx) = channel();
    let handle = std::thread::spawn(move || {
        run(
            rx,
            // A name nothing can match, so this exercises the path a user hits when the
            // receiver is switched off.
            Some("::no such device ::".into()),
            -60.0,
            Holds::default(),
            move |frame| {
                let _ = frames_tx.send((start.elapsed(), frame.state, frame.notice.clone()));
            },
        );
    });
    std::thread::sleep(Duration::from_millis(1500));
    tx.send(Cmd::Shutdown).unwrap();
    handle.join().unwrap();

    let frames: Vec<_> = frames_rx.try_iter().collect();
    // The first frame is late by one enumeration (~0.5 s), then the search is throttled to
    // 1 Hz and the rest arrive at the tick rate. Eight is the conservative floor for 1.5 s.
    assert!(
        frames.len() >= 8,
        "expected at least 8 frames in 1.5 s, got {}: {:?}",
        frames.len(),
        frames.iter().map(|(t, _, _)| *t).collect::<Vec<_>>()
    );
    for (at, state, notice) in &frames {
        assert_eq!(*state, TriggerState::NoDevice, "frame at {at:?}");
        // The window must be able to say *why* nothing is happening. A silent "no device" is
        // the failure this guards: the user is left to guess between a wrong name, a sleeping
        // receiver and a broken tool.
        assert!(
            notice.as_deref().is_some_and(|n| n.contains("No input device matches")),
            "frame at {at:?} carried no explanation: {notice:?}"
        );
    }
    // And the stamps must advance monotonically, so the UI can drop a frame that arrives out
    // of order rather than drawing it.
    let stamps: Vec<Duration> = frames.iter().map(|(t, _, _)| *t).collect();
    assert!(stamps.windows(2).all(|w| w[0] <= w[1]), "{stamps:?}");
}
