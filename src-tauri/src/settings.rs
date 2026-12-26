/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! What the window remembers between launches.
//!
//! One JSON file at `~/.config/speakwith/level_trigger.json`, beside the `preferences.yaml`
//! this tool already reads. A distinct filename rather than a section inside SpeakWith's own
//! preferences: these are the *trigger's* settings, and a reader who opens SpeakWith's prefs
//! should not find another program's state in there.
//!
//! **Watching IS remembered, and the danger it used to carry is now handled where it
//! belongs.** This file used to say the opposite, and the reasoning was sound as far as it
//! went: at a threshold below the microphone's floor a watching-on launch fires `start` at
//! once — harmless in itself, SpeakWith ignores a command for what it is already doing — but
//! the latch then believed it owned that take, and the first silence hold afterwards fired
//! `power-off` and ended a session the user had begun by hand. Starting paused made that
//! impossible by never deciding anything at all.
//!
//! What replaced it is narrower and does not cost the user a click every launch:
//! `Latch::tick` ignores a level that was already up when the process started, so the first
//! below→above **crossing** after launch is the first edge. A restored watching session
//! therefore cannot claim a take merely because the level was already up when it opened. At
//! the default −100 dBFS — under the microphone's own floor, so the level never dips below it
//! — that means nothing is claimed at all until the threshold is raised. At an ordinary
//! threshold the wait is one gap between words, after which the tool drives dictation
//! normally: the gate is about the launch instant, not a standing refusal.
//! The key is `watching`, not `paused` — the saved value is the switch the user left on, and
//! `startup` acts on it as long as the saved slot resolves to a name. It does **not** ask
//! whether that microphone is connected: the receiver is usually switched on after the window
//! is already open, so a connectedness check would turn the switch off at the one moment it
//! matters. An absent name opens no stream and sends nothing — see `lib::restore_watching`.
//! See `latch::Latch::tick` and `audio::tests::a_restored_watching_session_waits_for_a_crossing`.
//!
//! **The slot LETTER is saved; the device name is not.** The name behind Mic A can be changed
//! inside SpeakWith at any time, so it is derived at every launch from the live defaults
//! domain. Saving it would let this tool open a microphone the slot no longer names — the
//! same drift the menu's re-read exists to prevent.
//!
//! A missing, unreadable or unparsable file is simply the defaults. There is nothing for the
//! user to do about it and nothing worth a warning row: the window opens as it did on day one.

use std::path::PathBuf;

/// The persisted window state. Every field is optional-by-default on read, so a file written
/// by an older build (or edited by hand, which the format invites) loads rather than resets
/// everything around the one key that went missing.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `"A"` / `"B"`. `None` means the user has not chosen, which is also the first-run state.
    pub slot: Option<String>,
    /// Absolute path to the "Sends to" bundle. Checked for existence on load — an app that
    /// has been deleted or moved falls back to the default pick rather than leaving the
    /// window pointed at nothing.
    pub app_path: Option<String>,
    pub threshold_db: f32,
    pub sound_hold_sec: f64,
    pub silence_hold_sec: f64,
    pub monitored: Vec<usize>,
    pub set_speakwith_input: bool,
    /// Was the Watching switch on when the window was last used?
    ///
    /// Restored by `startup`, but only when the saved slot still resolves to a connected
    /// device — the same gate `pause` applies, and for the same reason. False on a first run
    /// and after any change that leaves the core with no microphone. See the module note for
    /// why this used to be absent on purpose.
    pub watching: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            slot: None,
            app_path: None,
            threshold_db: crate::DEFAULT_THRESHOLD_DB,
            sound_hold_sec: crate::DEFAULT_SOUND_HOLD_SEC,
            silence_hold_sec: crate::DEFAULT_SILENCE_HOLD_SEC,
            monitored: vec![0],
            set_speakwith_input: false,
            watching: false,
        }
    }
}

impl Settings {
    /// Read the file, or the defaults. Never fails: see the module note.
    pub fn load() -> Self {
        let Some(path) = path() else {
            return Self::default();
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// Write the file, replacing it atomically.
    ///
    /// Temp-then-rename, not a truncating write: this is called on every control change, and
    /// a crash or a full disk partway through a plain write would leave a half-written file
    /// that the next launch reads as "no settings". `rename` within the same directory is
    /// atomic, so the file is either the old one or the new one.
    ///
    /// Errors are swallowed on purpose. The failure a user cares about is a setting that does
    /// not take effect, and the setting HAS taken effect — it is in the running core either
    /// way. A warning row for "could not write your preferences" would interrupt the thing
    /// they are actually doing to report something they cannot act on.
    pub fn save(&self) {
        let Some(path) = path() else { return };
        let Some(dir) = path.parent() else { return };
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let Ok(text) = serde_json::to_string_pretty(self) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_err() {
            return;
        }
        if std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    /// The saved "Sends to" bundle, if it is still installed. A path that no longer resolves
    /// answers `None` so the caller falls back to the ordinary default pick.
    pub fn existing_app_path(&self) -> Option<&str> {
        let p = self.app_path.as_deref()?;
        std::path::Path::new(p).exists().then_some(p)
    }
}

fn path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config/speakwith/level_trigger.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_match_the_constants_the_window_opens_with() {
        let d = Settings::default();
        assert_eq!(d.threshold_db, crate::DEFAULT_THRESHOLD_DB);
        assert_eq!(d.sound_hold_sec, crate::DEFAULT_SOUND_HOLD_SEC);
        assert_eq!(d.silence_hold_sec, crate::DEFAULT_SILENCE_HOLD_SEC);
        assert_eq!(d.monitored, vec![0]);
        // First run chooses no slot and no app: the microphone row says "Choose…" and
        // Watching is refused until it does not.
        assert_eq!(d.slot, None);
        assert_eq!(d.app_path, None);
        // And the switch that moves SpeakWith's microphone is off.
        assert!(!d.set_speakwith_input);
        // So is Watching: a user who has never chosen a microphone cannot have left it on.
        assert!(!d.watching);
    }

    #[test]
    fn a_file_missing_a_key_keeps_the_rest_instead_of_resetting() {
        // `#[serde(default)]` on the struct. A build that adds a field must not throw away
        // the threshold someone spent a minute setting against their own voice.
        let s: Settings = serde_json::from_str(r#"{"threshold_db": -62.5}"#).unwrap();
        assert_eq!(s.threshold_db, -62.5);
        assert_eq!(s.silence_hold_sec, crate::DEFAULT_SILENCE_HOLD_SEC);
        assert_eq!(s.monitored, vec![0]);
    }

    #[test]
    fn nonsense_in_the_file_is_the_defaults_rather_than_an_error() {
        assert_eq!(
            serde_json::from_str::<Settings>("not json at all").unwrap_or_default(),
            Settings::default()
        );
    }

    #[test]
    fn watching_is_saved_under_its_own_name_and_never_as_paused() {
        // The replacement for `there_is_no_paused_field_to_restore`, which pinned the older
        // rule that nothing about watching was persisted at all. Two things still hold and
        // are worth a failing test:
        //
        // 1. The saved value is the SWITCH, not its inverse. A file key called `paused` read
        //    back into a field called `watching` is one rename away from launching a tool
        //    that watches when the user left it off — the exact failure the old rule feared.
        // 2. The default is off, so a file written by an older build (which has no such key)
        //    opens exactly as it did before: not watching.
        //
        // What makes restoring it safe at all is NOT in this file: `latch::Latch::tick`
        // ignores a level that was already up at process start, and
        // `audio::tests::a_restored_watching_session_waits_for_a_crossing` pins that a
        // restored session sends nothing until a real crossing.
        let json = serde_json::to_string(&Settings::default()).unwrap();
        assert!(json.contains(r#""watching":false"#), "{json}");
        assert!(!json.contains("paused"), "{json}");

        let older: Settings = serde_json::from_str(r#"{"slot": "A"}"#).unwrap();
        assert!(!older.watching, "a file with no key must open not watching");
    }

    #[test]
    fn an_app_path_that_no_longer_exists_is_not_offered() {
        let s = Settings {
            app_path: Some("/nonexistent/Gone.app".into()),
            ..Settings::default()
        };
        assert_eq!(s.existing_app_path(), None);
        let here = Settings {
            app_path: Some("/Applications".into()),
            ..Settings::default()
        };
        assert_eq!(here.existing_app_path(), Some("/Applications"));
    }

    #[test]
    fn a_round_trip_through_the_file_format_changes_nothing() {
        let s = Settings {
            slot: Some("B".into()),
            app_path: Some("/Applications/SpeakWith.app".into()),
            threshold_db: -57.5,
            sound_hold_sec: 0.25,
            silence_hold_sec: 3.5,
            monitored: vec![0, 2],
            set_speakwith_input: true,
            watching: true,
        };
        let text = serde_json::to_string_pretty(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), s);
    }
}
