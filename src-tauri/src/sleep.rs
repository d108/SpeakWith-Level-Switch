/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! Closing the microphone when the Mac goes quiet, and opening it again when it comes back.
//!
//! **Why this is a sibling module and not part of [`crate::audio`].** `audio.rs` owns the
//! `cpal::Stream`, which is `!Send` and therefore pinned to the `level-trigger-audio` thread;
//! nothing here may touch it. These observers run on the **main** thread — AppKit and
//! distributed notifications are delivered through the registering thread's run loop, and the
//! audio thread has no run loop at all — and their whole job is to put a
//! [`Cmd::EnterQuiet`] / [`Cmd::LeaveQuiet`] onto the existing channel. The drop and the
//! rebuild then happen where the stream lives.
//!
//! **Why three signals and not one.** Displays can go dark while `pmset -g log` never
//! prints `Entering Sleep` — another process, or this process's own open input, can hold a
//! power assertion all night. So `NSWorkspaceWillSleepNotification` on its own is a signal
//! that may simply never arrive, which is precisely the failure this module exists to fix.
//! Display sleep still fires `screensDidSleep`; and a sleep script that wants the
//! microphone closed *before* it asks the Mac to sleep needs a third, process-external way
//! in. See [`QuietReason`].
//!
//! **Nothing here is persisted.** `level_trigger.json` keeps the user's `watching` switch and
//! must not learn about quiet: a quiet that outlived the sleep that caused it would open the
//! window deaf, with the switch still showing on.

use std::ptr::NonNull;
use std::sync::mpsc::Sender;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceScreensDidSleepNotification,
    NSWorkspaceScreensDidWakeNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{NSDistributedNotificationCenter, NSNotification, NSString};

use crate::audio::{Cmd, QuietReason};

/// The distributed notification another process posts to close the microphone.
///
/// Documented in this repo's `README.md`, which is the copy a sleep script's author will
/// read. **Posters must set `deliverImmediately`** — AppKit suspends ordinary
/// distributed-notification delivery for an app that is not active, and this app is never
/// frontmost at the hour that matters, so a coalesced notification would arrive after the Mac
/// was already asleep.
pub const QUIET_NOTIFICATION: &str = "com.speakwith.LevelTrigger.quiet";

/// The matching resume signal. Also cleared by either wake notification, so a script that
/// quiets the trigger and then fails to put the Mac to sleep does not leave it deaf — see
/// [`crate::audio::QuietReasons`].
pub const RESUME_NOTIFICATION: &str = "com.speakwith.LevelTrigger.resume";

/// Observer tokens. Dropping this unregisters every observer, so it is kept for the life of
/// the process — `addObserverForName:…:usingBlock:` returns a token that *is* the registration,
/// and letting it fall out of scope is the quiet way to wire up five observers that never fire.
pub struct SleepObservers {
    _tokens: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

/// Register the sleep and wake observers. **Main thread only.**
///
/// `tx` is a clone of the audio channel's sender. A send that fails means the audio thread
/// has stopped, which happens only at quit; there is nothing useful to do about it here, so
/// it is logged and dropped rather than unwrapped — a panic on the main thread during
/// shutdown would be a crash report for a successful quit.
pub fn observe(tx: Sender<Cmd>) -> SleepObservers {
    let mut tokens = Vec::new();

    // `NSWorkspace`'s **own** notification center. These four names are posted nowhere else:
    // registering them on `NSNotificationCenter::defaultCenter` compiles, runs, and never
    // fires once.
    let workspace = NSWorkspace::sharedWorkspace();
    let center = workspace.notificationCenter();

    let pairs: [(&'static objc2_foundation::NSNotificationName, Cmd, &str); 4] = unsafe {
        [
            (
                NSWorkspaceScreensDidSleepNotification,
                Cmd::EnterQuiet(QuietReason::Screens),
                "screens slept",
            ),
            (
                NSWorkspaceScreensDidWakeNotification,
                Cmd::LeaveQuiet(QuietReason::Screens),
                "screens woke",
            ),
            (
                NSWorkspaceWillSleepNotification,
                Cmd::EnterQuiet(QuietReason::System),
                "system sleeping",
            ),
            (
                NSWorkspaceDidWakeNotification,
                Cmd::LeaveQuiet(QuietReason::System),
                "system woke",
            ),
        ]
    };

    for (name, cmd, label) in pairs {
        let tx = tx.clone();
        let label = label.to_string();
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            eprintln!("[level-trigger] {label} -> {cmd:?}");
            if tx.send(cmd.clone()).is_err() {
                eprintln!("[level-trigger] the audio thread has stopped; {label} ignored");
            }
        });
        // SAFETY: `name` is one of AppKit's own notification-name statics, the object filter
        // is `None` (any poster), and the queue is `None` so the block runs on the posting
        // thread — which for these four is the main thread. The block only sends on an
        // `mpsc::Sender`.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
        };
        tokens.push(token);
    }

    // The process-external entry. A separate center: distributed notifications do not pass
    // through `NSWorkspace`'s.
    let distributed = NSDistributedNotificationCenter::defaultCenter();
    for (name, cmd, label) in [
        (
            QUIET_NOTIFICATION,
            Cmd::EnterQuiet(QuietReason::External),
            "quiet requested",
        ),
        (
            RESUME_NOTIFICATION,
            Cmd::LeaveQuiet(QuietReason::External),
            "resume requested",
        ),
    ] {
        let tx = tx.clone();
        let label = label.to_string();
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            eprintln!("[level-trigger] {label} -> {cmd:?}");
            if tx.send(cmd.clone()).is_err() {
                eprintln!("[level-trigger] the audio thread has stopped; {label} ignored");
            }
        });
        let ns_name = NSString::from_str(name);
        // SAFETY: as above. The name is this crate's own constant, not user input.
        let token = unsafe {
            distributed.addObserverForName_object_queue_usingBlock(
                Some(&ns_name),
                None,
                None,
                &block,
            )
        };
        tokens.push(token);
    }

    eprintln!(
        "[level-trigger] sleep observers up: screensDidSleep/Wake, willSleep/didWake, \
         {QUIET_NOTIFICATION}, {RESUME_NOTIFICATION}"
    );
    SleepObservers { _tokens: tokens }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notification_names_are_the_ones_the_readme_documents() {
        // A sleep script posts these by string. A rename here with the README left alone is a
        // trigger that silently stops answering, so the names are pinned on both sides.
        assert_eq!(QUIET_NOTIFICATION, "com.speakwith.LevelTrigger.quiet");
        assert_eq!(RESUME_NOTIFICATION, "com.speakwith.LevelTrigger.resume");
        let readme = include_str!("../../README.md");
        assert!(
            readme.contains(QUIET_NOTIFICATION),
            "the README must name the quiet notification"
        );
        assert!(
            readme.contains(RESUME_NOTIFICATION),
            "the README must name the resume notification"
        );
        assert!(
            readme.contains("deliverImmediately"),
            "the README must tell posters to deliver immediately, or a sleeping Mac never \
             hears the signal"
        );
    }
}
