/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! SpeakWith's two saved microphone slots, read out of the **target app's** defaults domain.
//!
//! The trigger's microphone menu is these two rows and nothing else. That is the point: this
//! tool exists to drive SpeakWith, so metering an input SpeakWith is not going to use is a
//! meter that answers the wrong question.
//!
//! **Where the names live, and where they do not.** The slots are `UserDefaults` strings
//! written by `InputDeviceViewModel` — `SpeakWith.audioInput.slotA` / `slotB` / `activeSlot`.
//! They are **not** in `~/.config/speakwith/preferences.yaml`; that file's legacy
//! `audio_input_device_name` can be empty even when both slots are set, and reading it
//! would then answer "no microphone configured". The domain is the chosen bundle's own
//! identifier, so pointing "Sends to" at a different build reads that build's slots.
//!
//! **Why `defaults` and not the plist file.** `~/Library/Preferences/<id>.plist` is a cache
//! `cfprefsd` owns; a value SpeakWith wrote seconds ago may not be in it yet. `defaults` goes
//! through `cfprefsd`, so it answers what the app itself would read.
//!
//! Two readers, deliberately: [`read_slots`] exports the whole domain once (startup, menu
//! open, app change — all off the audio thread), while [`active_slot`] reads the single key
//! and is the only one the audio thread calls, on the edge, where milliseconds sit in front
//! of the user's first word.

use std::path::Path;
use std::process::Command;

/// The three values the trigger needs out of SpeakWith's defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Slots {
    /// Slot A's saved device name. `None` when the key is absent; `Some("")` is impossible —
    /// an empty string is normalised to `None` by [`read_slots`], because inside SpeakWith an
    /// empty slot means "system default", which is **not** a name this tool can meter or
    /// check for presence.
    pub slot_a: Option<String>,
    pub slot_b: Option<String>,
    /// Which slot SpeakWith currently has active, as it last wrote it. `None` when the key is
    /// absent — SpeakWith itself defaults to `"A"` in that case, but saying so here would
    /// turn "I could not read it" into a confident claim, and the one caller that compares
    /// against it is better off sending a redundant URL than skipping a needed one.
    pub active: Option<String>,
}

impl Slots {
    /// The saved device name for `"A"` or `"B"`. Any other spelling answers `None` rather
    /// than falling back to A: the caller is naming a slot, not asking for a default.
    pub fn device_for(&self, slot: &str) -> Option<&str> {
        match slot {
            "A" => self.slot_a.as_deref(),
            "B" => self.slot_b.as_deref(),
            _ => None,
        }
    }
}

const SLOT_A_KEY: &str = "SpeakWith.audioInput.slotA";
const SLOT_B_KEY: &str = "SpeakWith.audioInput.slotB";
const ACTIVE_SLOT_KEY: &str = "SpeakWith.audioInput.activeSlot";

/// The bundle identifier of an installed `.app`, which is also its defaults domain.
///
/// Read from the bundle rather than guessed: two installed SpeakWith builds can share one
/// identifier, so the identifier cannot be derived from the name — and a debug domain may
/// hold none of the three keys.
pub fn bundle_id_of_app(app: &Path) -> Option<String> {
    let value = plist::Value::from_file(app.join("Contents/Info.plist")).ok()?;
    Some(
        value
            .as_dictionary()?
            .get("CFBundleIdentifier")?
            .as_string()?
            .to_string(),
    )
}

/// Every slot value in one `defaults export`, for the menu and for startup.
///
/// A domain that does not exist, an unparsable export and a missing key are all simply
/// absent values — there is nothing for the user to act on in the difference, and the one
/// thing they must not see is a slot row claiming a device that was never configured.
pub fn read_slots(bundle_id: &str) -> Slots {
    let Some(dict) = export_domain(bundle_id) else {
        return Slots::default();
    };
    let string = |key: &str| -> Option<String> {
        let raw = dict.get(key)?.as_string()?.trim();
        (!raw.is_empty()).then(|| raw.to_string())
    };
    Slots {
        slot_a: string(SLOT_A_KEY),
        slot_b: string(SLOT_B_KEY),
        active: string(ACTIVE_SLOT_KEY),
    }
}

/// Just `activeSlot`, as one `defaults read`.
///
/// **Called on the audio thread, on the rising edge, immediately before `start`** — so it
/// must be both fresh and cheap. Fresh because SpeakWith's own Mic A/B hotkey can flip the
/// slot at any moment and a cached answer would make this tool send a redundant URL (a toast
/// the user did not ask for) or, worse, skip a needed one. Cheap because every millisecond
/// here sits in front of the first word: one key, not the whole domain.
pub fn active_slot(bundle_id: &str) -> Option<String> {
    let out = Command::new("/usr/bin/defaults")
        .args(["read", bundle_id, ACTIVE_SLOT_KEY])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!raw.is_empty()).then_some(raw)
}

/// `defaults export <domain> -` → the domain as an XML plist on stdout, parsed.
fn export_domain(bundle_id: &str) -> Option<plist::Dictionary> {
    let out = Command::new("/usr/bin/defaults")
        .args(["export", bundle_id, "-"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    plist::Value::from_reader_xml(std::io::Cursor::new(out.stdout))
        .ok()?
        .into_dictionary()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_domain_that_does_not_exist_reads_as_no_slots() {
        // Not an error the user can act on: a build that has never saved a slot and a build
        // that is not installed look the same from here, and both mean "nothing to meter".
        let slots = read_slots("com.ikisystems.speakwith.does.not.exist.ever");
        assert_eq!(slots, Slots::default());
        assert_eq!(active_slot("com.ikisystems.speakwith.does.not.exist.ever"), None);
    }

    #[test]
    fn device_for_names_a_slot_and_never_guesses_one() {
        let slots = Slots {
            slot_a: Some("Desk Microphone".into()),
            slot_b: Some("USB Microphone".into()),
            active: Some("A".into()),
        };
        assert_eq!(slots.device_for("A"), Some("Desk Microphone"));
        assert_eq!(slots.device_for("B"), Some("USB Microphone"));
        // Lower case is not normalised here — callers hold the upper-case spelling the app
        // writes, and silently mapping an unknown spelling onto A is how a user ends up on
        // the wrong microphone.
        assert_eq!(slots.device_for("a"), None);
        assert_eq!(slots.device_for("C"), None);
        assert_eq!(slots.device_for(""), None);
    }

    #[test]
    fn an_unset_slot_is_absent_rather_than_empty() {
        // Inside SpeakWith an empty slot string means "system default". This tool cannot
        // meter that or check it against the device list, so it must not be offered as a
        // satisfied choice — `None` is what the Watching gate tests for.
        let slots = Slots {
            slot_a: None,
            slot_b: Some("USB Microphone".into()),
            active: None,
        };
        assert_eq!(slots.device_for("A"), None);
    }

    #[test]
    fn a_bundle_without_an_info_plist_has_no_domain() {
        assert_eq!(bundle_id_of_app(Path::new("/nonexistent/Nope.app")), None);
    }
}
