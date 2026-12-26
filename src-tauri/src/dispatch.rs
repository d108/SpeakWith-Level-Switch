/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! Finding the right SpeakWith and handing it a URL.
//!
//! **Addressed by path, never by bundle identifier.** Two installed SpeakWith builds can
//! share one identifier, so `open -b <id>` is a coin toss between them — and the loser
//! case is silent: the URL opens an app the user is not looking at.
//!
//! The scheme is **read out of the target's own `Info.plist`**, not hardcoded.
//! `SpeakWith-DEBUG` registers `speakwith-debug`; every other build registers `speakwith`.

use std::io;
use std::path::{Path, PathBuf};

use objc2_app_kit::{NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSString, NSURL};

use crate::latch::Verb;

/// An installed app this tool can drive.
//
// `rename_all` matters now that a field has two words in it: the window reads these as
// `bundleId`, matching every other wire shape in this crate. `path`, `name` and `scheme`
// are unchanged by it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppCandidate {
    /// Absolute path to the `.app` bundle — what actually gets passed to `open -a`.
    pub path: String,
    /// `SpeakWith Dev`, `SpeakWith`, … — the bundle's file name without `.app`.
    pub name: String,
    /// The URL scheme this bundle registers.
    pub scheme: String,
    /// The bundle identifier, which is also the defaults domain its microphone slots live
    /// in. `None` for a bundle whose `Info.plist` would not parse — the slot rows then read
    /// as unset rather than as someone else's slots.
    pub bundle_id: Option<String>,
}

/// Where SpeakWith builds are normally installed: `/Applications`, then `~/Applications`.
fn search_roots() -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }
    roots
}

/// First `CFBundleURLSchemes` entry in the bundle's `Info.plist`, or `None` if the bundle
/// registers no scheme (in which case it is not a SpeakWith this tool can drive).
pub fn scheme_of_app(app: &Path) -> Option<String> {
    let plist_path = app.join("Contents/Info.plist");
    let value = plist::Value::from_file(&plist_path).ok()?;
    let types = value
        .as_dictionary()?
        .get("CFBundleURLTypes")?
        .as_array()?;
    for entry in types {
        if let Some(schemes) = entry
            .as_dictionary()
            .and_then(|d| d.get("CFBundleURLSchemes"))
            .and_then(|s| s.as_array())
        {
            if let Some(first) = schemes.first().and_then(|s| s.as_string()) {
                return Some(first.to_string());
            }
        }
    }
    None
}

/// Every installed SpeakWith, as the "Sends to" picker's rows.
///
/// A bundle qualifies on two counts: its name starts with `SpeakWith`, and it declares a
/// `speakwith*` URL scheme. The second test is what keeps an unrelated app with a similar
/// name out of a list whose rows all claim to accept dictation commands. One directory level
/// below each root is searched too, because the development build installs into its own
/// `SpeakWith Dev/` folder.
pub fn installed_apps() -> Vec<AppCandidate> {
    let mut out: Vec<AppCandidate> = Vec::new();
    let mut consider = |path: PathBuf| {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        if !name.starts_with("SpeakWith") {
            return;
        }
        let Some(scheme) = scheme_of_app(&path) else {
            return;
        };
        if !scheme.starts_with("speakwith") {
            return;
        }
        let bundle_id = crate::slots::bundle_id_of_app(&path);
        let path = path.to_string_lossy().to_string();
        if out.iter().any(|c| c.path == path) {
            return;
        }
        out.push(AppCandidate {
            path,
            name,
            scheme,
            bundle_id,
        });
    };

    for root in search_roots() {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("app") {
                consider(path);
            } else if path.is_dir() {
                // One level down: `/Applications/SpeakWith Dev/SpeakWith Dev.app`.
                if let Ok(inner) = std::fs::read_dir(&path) {
                    for e in inner.flatten() {
                        let p = e.path();
                        if p.extension().and_then(|x| x.to_str()) == Some("app") {
                            consider(p);
                        }
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// What the picker should land on before the user has chosen: the development build if it is
/// installed, otherwise the first candidate.
pub fn default_app() -> Option<AppCandidate> {
    let apps = installed_apps();
    apps.iter()
        .find(|a| a.name.contains("Dev"))
        .cloned()
        .or_else(|| apps.first().cloned())
}

/// The URL a verb sends to a given bundle.
pub fn url_for(scheme: &str, verb: Verb) -> String {
    format!("{scheme}://live-dictation/{}", verb.url_path())
}

/// The URL that makes SpeakWith's saved slot `slot` ("A" or "B") the active input.
///
/// **Not a [`Verb`].** The latch decides exactly two things and this is not one of them —
/// it is a precondition the session applies before asking for a take, so putting it in the
/// verb enum would hand the latch a third edge it has no rule for.
///
/// The app parses the slot strictly, so a spelling this function was handed carelessly is a
/// silent no-op on the other side rather than a switch to A.
pub fn url_for_slot(scheme: &str, slot: &str) -> String {
    format!("{scheme}://live-dictation/input-slot?slot={slot}")
}

/// Send one latch verb. A thin wrapper over [`send_url`] so the verb spelling lives in
/// exactly one place.
pub fn send(app_path: &str, scheme: &str, verb: Verb) -> io::Result<String> {
    send_url(app_path, &url_for(scheme, verb))
}

/// Hand an already-built URL to the app at `app_path`, **without taking window focus**.
///
/// The one door out of this crate: every verb and the slot URL go through it, so none of
/// them can grow its own focus behaviour.
///
/// `NSWorkspace`, not `/usr/bin/open -g`. `open`'s `-g` ("do not bring the application to the
/// foreground") is advisory for URL delivery: handing a URL to a named app fronted it anyway,
/// so window focus flipped on every trigger — several times a minute, over whatever the user
/// was actually typing into. `activates = false` on an `NSWorkspace.OpenConfiguration` is the
/// documented way to say the same thing and is honoured.
///
/// It also removes the subprocess. `open` is a second GUI-capable process asking
/// LaunchServices to front something, and spawning one on a 10 Hz loop meant either reaping a
/// child on the audio thread or accumulating zombies. This call returns immediately and
/// reports failures through the completion handler, which is dropped: a URL that nothing
/// claims is already covered by the app-path resolution above.
///
/// Called from the audio thread. `NSWorkspace` does not require the main thread for this.
pub fn send_url(app_path: &str, url: &str) -> io::Result<String> {
    let target = NSURL::URLWithString(&NSString::from_str(url))
        .ok_or_else(|| io::Error::other(format!("not a URL: {url}")))?;
    let app = NSURL::fileURLWithPath(&NSString::from_str(app_path));

    let config = NSWorkspaceOpenConfiguration::configuration();
    config.setActivates(false);
    // A trigger that fires all day has no business in the user's Recent Items.
    config.setAddsToRecentItems(false);

    let urls = NSArray::from_retained_slice(&[target]);
    NSWorkspace::sharedWorkspace().openURLs_withApplicationAtURL_configuration_completionHandler(
        &urls, &app, &config, None,
    );
    Ok(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_carry_the_two_verbs_and_the_bundles_own_scheme() {
        assert_eq!(
            url_for("speakwith", Verb::Start),
            "speakwith://live-dictation/start"
        );
        assert_eq!(
            url_for("speakwith", Verb::PowerOff),
            "speakwith://live-dictation/power-off"
        );
        // The DEBUG build's scheme differs; hardcoding `speakwith` would send its commands
        // to whichever other build happens to be installed.
        assert_eq!(
            url_for("speakwith-debug", Verb::Start),
            "speakwith-debug://live-dictation/start"
        );
    }

    #[test]
    fn the_slot_url_names_the_slot_and_the_bundles_own_scheme() {
        assert_eq!(
            url_for_slot("speakwith", "A"),
            "speakwith://live-dictation/input-slot?slot=A"
        );
        assert_eq!(
            url_for_slot("speakwith-debug", "B"),
            "speakwith-debug://live-dictation/input-slot?slot=B"
        );
    }

    #[test]
    fn scheme_of_a_bundle_without_an_info_plist_is_none() {
        assert_eq!(scheme_of_app(Path::new("/nonexistent/Nope.app")), None);
    }

    #[test]
    fn enumeration_never_panics_on_this_machine() {
        // Whatever is installed, every row must be self-consistent: an absolute bundle path
        // and a scheme this tool knows how to address.
        for app in installed_apps() {
            assert!(app.path.starts_with('/'), "{app:?}");
            assert!(app.path.ends_with(".app"), "{app:?}");
            assert!(app.scheme.starts_with("speakwith"), "{app:?}");
            assert!(app.name.starts_with("SpeakWith"), "{app:?}");
            // A bundle that declares a SpeakWith URL scheme has an `Info.plist` that
            // parsed, so its identifier is readable too — if this ever fails, the slot
            // rows would be silently empty for a build the picker still offers.
            assert!(app.bundle_id.is_some(), "{app:?}");
        }
    }
}
