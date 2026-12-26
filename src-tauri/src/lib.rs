/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

//! SpeakWith Level Switch — the thin Tauri shell.
//!
//! Everything that decides anything lives in [`audio`], [`latch`], [`meter`] and
//! [`dispatch`]. This file owns exactly two things: the channel to the audio thread, and the
//! commands the window can call. The React side renders frames and sends commands; it holds
//! no trigger state of its own, so a reload cannot desynchronise the latch from the meter.
//!
//! [`protocol`] is what crosses the channel in each direction and [`stream`] is the cpal open
//! path; both were part of `audio` and `audio` still re-exports their public types. The
//! reading order for the whole crate is in `ARCHITECTURE.md` at the repository root.

pub mod audio;
pub mod dispatch;
pub mod latch;
pub mod meter;
pub mod protocol;
pub mod settings;
pub mod sleep;
pub mod slots;
pub mod stream;

use std::sync::Mutex;
use std::sync::mpsc::{Sender, channel};

use tauri::Emitter;

use audio::{Cmd, LevelFrame};
use latch::Holds;
use settings::Settings;

/// The only state the shell holds: the way to talk to the audio thread, plus the one value a
/// command has to *read* rather than forward.
///
/// `slot_device` is the saved device name of the chosen slot, mirrored here so `pause` can
/// refuse to start watching nothing without a round-trip to the audio thread. It is a mirror
/// and not a second source of truth: `set_slot` writes both in the same call, and the audio
/// thread refuses the same un-pause on its own copy, so a divergence costs a refusal rather
/// than a wrong decision.
struct Bridge {
    tx: Mutex<Sender<Cmd>>,
    slot_device: Mutex<Option<String>>,
    /// What the window will reopen with. Written through on every control change — these are
    /// user-driven and rare, so there is nothing to debounce and a crash between a change and
    /// a batched write would silently lose it.
    settings: Mutex<Settings>,
}

impl Bridge {
    fn send(&self, cmd: Cmd) -> Result<(), String> {
        self.tx
            .lock()
            .map_err(|_| "audio thread channel is poisoned".to_string())?
            .send(cmd)
            .map_err(|_| "the audio thread has stopped".to_string())
    }

    fn set_slot_device(&self, name: Option<String>) -> Result<(), String> {
        *self
            .slot_device
            .lock()
            .map_err(|_| "the slot mirror is poisoned".to_string())? = name;
        Ok(())
    }

    fn slot_device(&self) -> Result<Option<String>, String> {
        Ok(self
            .slot_device
            .lock()
            .map_err(|_| "the slot mirror is poisoned".to_string())?
            .clone())
    }

    /// Change the remembered settings and write them out.
    ///
    /// The write happens under the lock: the file is a few hundred bytes and these calls come
    /// from a human moving a control, so there is no contention worth engineering around —
    /// and releasing first would let two changes race into the wrong final file.
    fn remember<F: FnOnce(&mut Settings)>(&self, f: F) {
        let Ok(mut held) = self.settings.lock() else {
            // A poisoned lock means some earlier call panicked mid-update. Dropping the write
            // loses a preference; taking down the command would lose the setting itself.
            return;
        };
        f(&mut held);
        held.save();
    }

    fn settings(&self) -> Settings {
        self.settings
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }
}

/// What the window needs once, at startup, to draw itself before the first frame arrives.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Startup {
    devices: Vec<String>,
    apps: Vec<dispatch::AppCandidate>,
    /// The app the picker opens on: the one saved from last time if it is still installed,
    /// otherwise the ordinary default pick.
    selected_app: Option<dispatch::AppCandidate>,
    /// The default app's two saved microphone slots, which ARE the microphone menu.
    slots: slots::Slots,
    /// The slot chosen last time, or `None` on a first run.
    ///
    /// **Nothing is preselected for a user who has never chosen.** Which microphone should
    /// drive the trigger is not something this tool can infer — SpeakWith's current
    /// `activeSlot` is where it is *now*, not a choice about what should drive anything. So
    /// the menu opens on "Choose…" and Watching stays refused until a row is picked.
    ///
    /// The slot LETTER is what was saved; the device name is resolved fresh below, because
    /// the name behind Mic A can be changed inside SpeakWith between launches.
    slot: Option<String>,
    device_name: Option<String>,
    threshold_db: f32,
    sound_hold_sec: f64,
    silence_hold_sec: f64,
    monitored: Vec<usize>,
    /// Whether the core is paused *after* `startup` has finished seeding it — which is no
    /// longer always true. The window must open showing whatever this says, because the one
    /// thing it may never do is claim to be watching while the core is not.
    ///
    /// Watching is restored when the file says it was on **and** the saved slot resolves to a
    /// device this machine currently reports. An unconnected or empty slot opens paused, exactly
    /// as `pause` would refuse it.
    paused: bool,
    /// The "Set SpeakWith's input" switch. Off, and the core agrees — see
    /// `audio::Config::set_speakwith_input` for why that default is not laziness.
    ///
    /// **Renamed by hand, because `rename_all = "camelCase"` gets this one wrong for a
    /// reader.** serde splits on `_`, so `set_speakwith_input` becomes `setSpeakwithInput` —
    /// lowercase `w` in the middle of the brand name. The window read `setSpeakWithInput`
    /// (the spelling anyone writing TypeScript against "SpeakWith" produces), got
    /// `undefined`, and so opened with the switch off while the core had been seeded with the
    /// saved `true`: the control lied about a setting that was in force. Fixed on this
    /// side rather than the window's, so the wire name reads as the product name does.
    /// Pinned by `the_startup_payload_spells_the_speakwith_mic_key_the_way_the_window_reads_it`.
    #[serde(rename = "setSpeakWithInput")]
    set_speakwith_input: bool,
    /// True when SpeakWith's own hands-free Level Mode is switched on. It holds the
    /// microphone in standby, where a `start` is a swallowed no-op — so this tool would move
    /// its meter and change nothing. Surfaced as one inline warning row rather than silently
    /// disabling anything.
    speakwith_level_mode: Option<bool>,
}

/// The defaults, used on a first run and whenever the settings file is missing or unreadable.
///
/// First-run holds and threshold.
///
/// **There is no default device any more.** An earlier build started on one hardcoded
/// microphone name, which on any other machine meant the window opened metering nothing
/// and saying that no input matched. The slot rows replace it: until one is chosen the
/// system default input is metered (so the threshold can be set against a live signal)
/// and `Watching` is refused.
/// **−100 is the first-run threshold.**
///
/// A radio receiver's voice channel can sit well above −100 dBFS even with the transmitter
/// off, and `activity_db` is `max(rms, peak)`, so the activity floor sits higher still.
/// −100 is therefore **below the floor**: the threshold is always satisfied, so nothing is
/// ever *below* it and the latch never sees the crossing it waits for — neither `start` nor
/// `power-off` fires until the threshold is raised above the "your floor" mark the slider
/// shows. Only true digital silence (−120) stays under it.
///
/// (Before the launch gate in `latch::Latch::tick`, the first live tick at this threshold was
/// an immediate `start` instead. That is what made a remembered "watching on" dangerous, and
/// it is the sentence this doc used to carry.)
///
/// That default is deliberate. The slider's range runs down to −120 so the value is
/// representable at all.
pub const DEFAULT_THRESHOLD_DB: f32 = -100.0;
pub const DEFAULT_SOUND_HOLD_SEC: f64 = 0.0;
pub const DEFAULT_SILENCE_HOLD_SEC: f64 = 2.0;

/// Is SpeakWith's own Level Mode on?
///
/// Read from the preference the app itself writes — `audio.recorder_level_mode_enabled`, which
/// lands in `~/.config/speakwith/preferences.yaml` (the storage root in `config.json`
/// holds artifacts, not this).
///
/// **`None` everywhere means "unknown", never "off".** A missing file, an unparsable value and
/// an absent key all return `None`, because the cost of the two answers is not symmetric: an
/// honest "I could not tell" sends the user to check SpeakWith, while a confident wrong "off"
/// leaves them watching a meter move and wondering why nothing is transcribed.
fn speakwith_level_mode_enabled() -> Option<bool> {
    let home = std::env::var_os("HOME")?;
    let path = std::path::PathBuf::from(home).join(".config/speakwith/preferences.yaml");
    let text = std::fs::read_to_string(path).ok()?;
    // A deliberate one-key scan rather than a YAML dependency: this is a hint row, and a
    // parser pulled in to read one boolean would be the larger risk. The key is matched up to
    // its colon, so a longer key that merely starts the same way cannot be mistaken for it.
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("recorder_level_mode_enabled:") {
            return match rest.trim() {
                "true" | "yes" | "on" => Some(true),
                "false" | "no" | "off" => Some(false),
                _ => None,
            };
        }
    }
    None
}

#[tauri::command]
fn startup(bridge: tauri::State<Bridge>) -> Startup {
    let settings = bridge.settings();
    let apps = dispatch::installed_apps();
    // The saved app if it is still installed, otherwise the ordinary default. A bundle that
    // was deleted or moved must not leave the picker pointed at a path nothing answers.
    let selected_app = settings
        .existing_app_path()
        .and_then(|p| apps.iter().find(|a| a.path == p).cloned())
        .or_else(dispatch::default_app);
    let slots = selected_app
        .as_ref()
        .and_then(|a| a.bundle_id.as_deref())
        .map(slots::read_slots)
        .unwrap_or_default();
    // Resolved from the live slots, never restored from the file: see `Startup::slot`.
    let slot = settings.slot.filter(|s| s == "A" || s == "B");
    let device_name = slot
        .as_deref()
        .and_then(|s| slots.device_for(s))
        .map(str::to_string);

    // Seed the core with everything that was restored. The audio thread was started with the
    // threshold and holds already (they are read before it spawns), but the app, the slot and
    // the channels are resolved here because they need the installed-app scan and a defaults
    // read — work that has no business on the setup path before the meter is running.
    //
    // Watching IS among them now — see below, and the module note in `settings.rs` for what
    // changed and why it is safe.
    let _ = bridge.set_slot_device(device_name.clone());
    if let Some(app) = selected_app.as_ref() {
        let _ = bridge.send(Cmd::SetApp {
            path: Some(app.path.clone()),
            scheme: app.scheme.clone(),
            bundle_id: app.bundle_id.clone(),
        });
    }
    let _ = bridge.send(Cmd::SetChannels(settings.monitored.clone()));
    let _ = bridge.send(Cmd::SetSpeakWithInput(settings.set_speakwith_input));
    let _ = bridge.send(Cmd::SetSlot {
        slot: slot.clone(),
        device_name: device_name.clone(),
    });

    // What the window draws its microphone menu with. Enumerating inputs costs the better
    // part of a second, so it is read once — and it is NOT consulted by the restore below.
    let devices = audio::input_device_names();
    // Restore Watching, under the same gate `pause` applies by hand: the file said it was on
    // and a slot resolves to a name. **Whether that name is connected right now is not
    // asked.** The order this is used in is window-first, receiver-second — the tool is
    // opened at login and the receiver is switched on afterwards — so refusing the restore
    // because CoreAudio has not seen the device yet means the switch is off at exactly the
    // moment it is wanted. A named device that is absent costs nothing: `build_device`
    // resolves by name and errors rather than falling back to the system default, so `active`
    // stays `None`, the frame stays `NoDevice`, and the status line says "No microphone"
    // until the stream binds. `Session::tick` re-tries that search every second, which is the
    // whole device search — there is no arrival callback and none is wanted.
    //
    // `SetPaused` must come after `SetSlot`: the core still refuses an un-pause with no slot
    // resolved at all, which is the one half of the gate that remains.
    let watching = restore_watching(settings.watching, device_name.as_deref());
    if watching {
        let _ = bridge.send(Cmd::SetPaused(false));
    }

    Startup {
        devices,
        apps,
        selected_app,
        slots,
        slot,
        device_name: None,
        threshold_db: settings.threshold_db,
        sound_hold_sec: settings.sound_hold_sec,
        silence_hold_sec: settings.silence_hold_sec,
        monitored: settings.monitored,
        // What the core is actually set to, after the seeding above. A restored watching
        // session cannot seize a take from a level that is already up: the latch waits for a
        // real below→above crossing (`latch::Latch::tick`). Once the level does dip and rise
        // — at an ordinary threshold, the first gap between words — it starts driving
        // dictation, which is what the user left the switch on for.
        paused: !watching,
        set_speakwith_input: settings.set_speakwith_input,
        speakwith_level_mode: speakwith_level_mode_enabled(),
    }
}

/// Re-read a build's saved microphone slots. Called when the microphone menu opens and when
/// the "Sends to" app changes, so a slot the user just changed inside SpeakWith shows up
/// without restarting this tool.
///
/// Off the audio thread, so it reads the whole domain in one `defaults export`.
#[tauri::command]
fn read_slots(bundle_id: Option<String>) -> slots::Slots {
    bundle_id
        .as_deref()
        .map(slots::read_slots)
        .unwrap_or_default()
}

/// Re-enumerate inputs. Called when the user opens the microphone menu, so a device plugged
/// in after launch appears without a restart.
#[tauri::command]
fn list_devices() -> Vec<String> {
    audio::input_device_names()
}

#[tauri::command]
fn list_apps() -> Vec<dispatch::AppCandidate> {
    dispatch::installed_apps()
}

/// Choose one of SpeakWith's saved slots. `slot` is `"A"` / `"B"`; `device_name` is what
/// SpeakWith has saved there, which the window read from the same `read_slots` call that drew
/// the menu — passing it back rather than re-reading it here keeps the label the user clicked
/// and the device this opens the same string.
#[tauri::command]
fn set_slot(
    bridge: tauri::State<Bridge>,
    slot: Option<String>,
    device_name: Option<String>,
) -> Result<(), String> {
    let device_name = device_name.filter(|n| !n.trim().is_empty());
    let slot = slot.filter(|s| s == "A" || s == "B");
    let cleared = device_name.is_none();
    bridge.remember(|s| {
        s.slot = slot.clone();
        // A slot with no device leaves the core with no microphone, so it stops watching
        // itself (`Cmd::SetSlot` in `audio.rs`) and the window mirrors that. The file has to
        // say the same thing, or choosing an empty slot now and Mic A later would reopen a
        // window that watches without the user ever switching it back on.
        if cleared {
            s.watching = false;
        }
    });
    bridge.set_slot_device(device_name.clone())?;
    bridge.send(Cmd::SetSlot { slot, device_name })
}

#[tauri::command]
fn set_speakwith_input(bridge: tauri::State<Bridge>, enabled: bool) -> Result<(), String> {
    bridge.remember(|s| s.set_speakwith_input = enabled);
    bridge.send(Cmd::SetSpeakWithInput(enabled))
}

#[tauri::command]
fn set_channels(bridge: tauri::State<Bridge>, channels: Vec<usize>) -> Result<(), String> {
    bridge.remember(|s| s.monitored = channels.clone());
    bridge.send(Cmd::SetChannels(channels))
}

#[tauri::command]
fn set_threshold(bridge: tauri::State<Bridge>, db: f32) -> Result<(), String> {
    bridge.remember(|s| s.threshold_db = db);
    bridge.send(Cmd::SetThreshold(db))
}

#[tauri::command]
fn set_holds(
    bridge: tauri::State<Bridge>,
    sound_sec: f64,
    silence_sec: f64,
) -> Result<(), String> {
    bridge.remember(|s| {
        s.sound_hold_sec = sound_sec;
        s.silence_hold_sec = silence_sec;
    });
    bridge.send(Cmd::SetHolds {
        sound_sec,
        silence_sec,
    })
}

#[tauri::command]
fn set_app_path(
    bridge: tauri::State<Bridge>,
    path: Option<String>,
    scheme: String,
    bundle_id: Option<String>,
) -> Result<(), String> {
    bridge.remember(|s| s.app_path = path.clone());
    bridge.send(Cmd::SetApp {
        path,
        scheme,
        bundle_id,
    })
}

/// Should a launch open watching?
///
/// The whole restore decision, pure and therefore testable: the file said Watching was on,
/// **and** the saved slot resolves to a device name. Connectedness is deliberately not part
/// of it — see the call site in [`startup`]. With no slot chosen there is no microphone to
/// claim to be watching, and the core refuses the un-pause anyway, so the launch stays paused.
fn restore_watching(saved: bool, device_name: Option<&str>) -> bool {
    saved && device_name.is_some()
}

/// Does macOS currently start this app at login?
///
/// **The OS is the source of truth, and nothing about this is stored in
/// `level_trigger.json`.** A login item can be removed in System Settings → General → Login
/// Items, and a remembered bool would then describe a registration that no longer exists —
/// the checkbox would claim the app starts at login while it does not. So the sheet asks
/// here every time it opens, and after every toggle.
///
/// The plugin registers a Launch Agent plist under `~/Library/LaunchAgents` rather than the
/// AppleScript login item: AppleScript would mean sending events to "System Events", which
/// under this app's hardened runtime needs an Apple-events entitlement and a TCC prompt — a
/// permission dialog to tick a checkbox.
#[tauri::command]
fn autostart_enabled(app: tauri::AppHandle) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

/// Turn the login item on or off, and answer with what the OS says afterwards.
///
/// The answer is a fresh `is_enabled` rather than the value that was asked for, so the
/// checkbox follows the registration and not the request. A failure is returned, not
/// swallowed: unlike a settings write (see `Settings::save`), this one the user can act on —
/// the app will simply not start at login, and the sheet says so.
#[tauri::command]
fn set_autostart(app: tauri::AppHandle, enabled: bool) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    let manager = app.autolaunch();
    if enabled {
        manager.enable()
    } else {
        manager.disable()
    }
    .map_err(|e| e.to_string())?;
    manager.is_enabled().map_err(|e| e.to_string())
}

/// Start or stop watching.
///
/// **Returns an error rather than silently refusing**, and the window reverts its switch on
/// one. One precondition: a slot is chosen and is not empty. An empty slot means "system
/// default" inside SpeakWith, which is a perfectly good setting *there* and no answer at all
/// *here*: this tool has to open a named device to meter it.
///
/// A name that CoreAudio does not currently report is **not** refused. Switching on while the
/// receiver is off is a legitimate order of operations, and sitting in `No microphone` until
/// the device appears is the honest report of it — the row note already says the device is
/// not connected, and the 1 s device search in [`audio::Session::tick`] binds the stream the
/// moment it does. Nothing is sent in the meantime, and the latch's below→above launch gate
/// is what keeps the first real samples from seizing a take started by hand.
#[tauri::command]
fn pause(bridge: tauri::State<Bridge>, paused: bool) -> Result<(), String> {
    if !paused {
        let chosen = bridge.slot_device()?;
        if chosen.is_none() {
            return Err("Choose Mic A or Mic B first.".to_string());
        }
    }
    bridge.send(Cmd::SetPaused(paused))?;
    // Remembered only once the core has accepted it, so a refused un-pause cannot leave a
    // file saying the window was watching when it never was.
    bridge.remember(|s| s.watching = !paused);
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let (tx, rx) = channel::<Cmd>();
    // Read once, here: the audio thread opens with the remembered threshold and holds rather
    // than the defaults, so the meter is never briefly measured against a threshold the user
    // did not set. The rest is restored by `startup`, which can afford the slower reads.
    let settings = Settings::load();
    let initial = settings.clone();
    // Cloned before `tx` moves into `Bridge`: the sleep observers put commands on the same
    // channel the window does, which is what keeps the stream drop on the audio thread.
    let sleep_tx = tx.clone();
    tauri::Builder::default()
        // Launch at login. A Launch Agent plist, not an AppleScript login item — see
        // `autostart_enabled`. The commands above are this app's own, so the window needs no
        // `autostart:allow-*` capability entry: a missing one of those fails silently, which
        // is the failure mode `capabilities/default.json` already warns about twice.
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .macos_launcher(tauri_plugin_autostart::MacosLauncher::LaunchAgent)
                .build(),
        )
        .manage(Bridge {
            tx: Mutex::new(tx),
            slot_device: Mutex::new(None),
            settings: Mutex::new(settings),
        })
        .invoke_handler(tauri::generate_handler![
            startup,
            list_devices,
            list_apps,
            read_slots,
            set_slot,
            set_speakwith_input,
            set_channels,
            set_threshold,
            set_holds,
            set_app_path,
            pause,
            autostart_enabled,
            set_autostart,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            // **Main thread, and the tokens are deliberately leaked.** AppKit and
            // distributed notifications arrive through the registering thread's run loop;
            // `setup` runs on the main thread's, and the audio thread has no run loop at all.
            //
            // The tokens *are* the registration — dropping them unregisters every observer,
            // which looks exactly like a feature that was never wired up — and they are
            // `Retained<ProtocolObject<…>>`, which is neither `Send` nor `Sync`, so Tauri's
            // `manage` cannot hold them. Nothing ends their usefulness short of the process
            // ending, so `forget` is the honest way to say "for the life of the app" rather
            // than a leak in the sense that matters.
            std::mem::forget(sleep::observe(sleep_tx));
            // One OS thread for the whole life of the app. `cpal::Stream` is `!Send`, so the
            // stream is built, played and dropped here and nowhere else; the `AppHandle` is
            // the only thing that crosses back.
            std::thread::Builder::new()
                .name("level-trigger-audio".into())
                .spawn(move || {
                    audio::run(
                        rx,
                        // No device yet. `startup` sends the restored slot a moment later;
                        // until then the meter runs on the system default, and `Watching` is
                        // refused regardless, so nothing is ever sent from the wrong input.
                        None,
                        initial.threshold_db,
                        Holds {
                            sound: std::time::Duration::from_secs_f64(initial.sound_hold_sec),
                            silence: std::time::Duration::from_secs_f64(initial.silence_hold_sec),
                        },
                        move |frame: LevelFrame| {
                            // A closed window is not an error: emitting into one returns Err
                            // and the thread carries on, which is what keeps quit clean.
                            let _ = handle.emit("level", frame);
                        },
                    );
                })?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The payload `startup` returns, with nothing in it that touches the filesystem or the
    /// audio host. Only the key names are under test.
    fn startup_payload() -> Startup {
        Startup {
            devices: vec![],
            apps: vec![],
            selected_app: None,
            slots: slots::Slots::default(),
            slot: Some("A".into()),
            device_name: None,
            threshold_db: DEFAULT_THRESHOLD_DB,
            sound_hold_sec: DEFAULT_SOUND_HOLD_SEC,
            silence_hold_sec: DEFAULT_SILENCE_HOLD_SEC,
            monitored: vec![0],
            paused: false,
            set_speakwith_input: true,
            speakwith_level_mode: None,
        }
    }

    #[test]
    fn the_startup_payload_spells_the_speakwith_mic_key_the_way_the_window_reads_it() {
        // The bug this pins cost an afternoon and looked like a persistence failure: the file
        // held `"set_speakwith_input": true`, the core was seeded with `true`, and the switch
        // opened OFF — because `rename_all = "camelCase"` splits on `_` and produced
        // `setSpeakwithInput`, while `App.tsx` reads `setSpeakWithInput` and therefore read
        // `undefined`. Nothing anywhere errored. A `#[serde(rename)]` fixes it; this test is
        // what stops the rename being tidied away as redundant.
        let json = serde_json::to_string(&startup_payload()).unwrap();
        assert!(json.contains(r#""setSpeakWithInput":true"#), "{json}");
        assert!(
            !json.contains("setSpeakwithInput"),
            "the lowercase-w spelling is what the window cannot read: {json}"
        );
    }

    #[test]
    fn the_startup_payload_reports_whether_the_core_is_paused() {
        // `paused` used to be the constant `true`. It is now whatever the restore decided, so
        // the window opens showing the switch the core is actually set to.
        let json = serde_json::to_string(&startup_payload()).unwrap();
        assert!(json.contains(r#""paused":false"#), "{json}");
    }

    #[test]
    fn the_restore_asks_for_a_slot_name_and_nothing_about_connectedness() {
        // All four cases of the whole gate. The one that matters is the first: a saved
        // Watching with a named slot opens watching even though nothing here has asked
        // CoreAudio anything, because the user may power the microphone on *after* opening
        // the window and a connectedness check would leave the switch off exactly then.
        assert!(restore_watching(true, Some("::no such device ::")));
        assert!(restore_watching(true, Some("USB Microphone")));
        // No slot resolved — there is no microphone to claim to be watching, and the core
        // refuses the un-pause too.
        assert!(!restore_watching(true, None));
        // The file said off. An appearing device must never turn it on.
        assert!(!restore_watching(false, Some("USB Microphone")));
        assert!(!restore_watching(false, None));
    }
}
