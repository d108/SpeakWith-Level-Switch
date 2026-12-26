/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

// The window. One column, no tabs, no sidebar, no router — a single-window utility.
//
// Every value shown comes from the Rust core's `LevelFrame`; nothing about the trigger is
// computed here. The one piece of local state is what the user has typed into a control but
// not yet had echoed back, and even that is sent to the core immediately.

import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import { SettingsSheet } from "./SettingsSheet";
import { ChannelRows } from "./controls/ChannelRows";
import { HoldField } from "./controls/HoldField";
import { PopupButton } from "./controls/PopupButton";
import { Switch } from "./controls/Switch";
import { ThresholdSlider } from "./controls/ThresholdSlider";
import type { AppCandidate, LevelFrame, Slots, Startup, TriggerState } from "./types";
import { formatDb } from "./types";
import { useAutoSize } from "./useAutoSize";

/** What the status line says, in the verbs the tool actually uses. */
const STATUS: Record<TriggerState, string> = {
  paused: "Paused — SpeakWith left as it is",
  quiet: "Microphone closed to allow sleep",
  quietHold: "Sleep requested — microphone stays open until this take ends",
  noDevice: "No microphone",
  notDelivering: "Microphone open, nothing arriving",
  listening: "Listening",
  rising: "Sound — starting",
  dictating: "Dictating",
  falling: "Quiet — stopping",
};

function clock(msSinceLaunch: number, launchedAt: number): string {
  return new Date(launchedAt + msSinceLaunch).toLocaleTimeString();
}

const NO_SLOTS: Slots = { slotA: null, slotB: null, active: null };

/** The two microphone rows, from whichever reading of the slots is current. */
function micItems(slots: Slots) {
  return [
    { id: "A", label: `Mic A — ${slots.slotA ?? "Not set"}` },
    { id: "B", label: `Mic B — ${slots.slotB ?? "Not set"}` },
  ];
}

/** The saved device name behind a slot letter, or `null` for an unset slot / no choice. */
function slotDevice(slots: Slots, slot: string | null): string | null {
  if (slot === "A") return slots.slotA;
  if (slot === "B") return slots.slotB;
  return null;
}

/**
 * Is a saved slot name currently reported by CoreAudio?
 *
 * Exact after trimming and case-folding, matching `audio::device_name_matches` in the core.
 * A saved name nothing reports is "not connected" — the row still shows it, because the user
 * needs to see which microphone they are missing, but Watching stays refused.
 */
function isConnected(devices: string[], name: string | null): boolean {
  if (!name) return false;
  const want = name.trim().toLowerCase();
  return devices.some((d) => d.trim().toLowerCase() === want);
}

export function App() {
  // Everything below starts empty and is filled by `startup`, then kept current by the `level`
  // event stream. Nothing in this window is computed locally.
  const [frame, setFrame] = useState<LevelFrame | null>(null);
  const [devices, setDevices] = useState<string[]>([]);
  const [apps, setApps] = useState<AppCandidate[]>([]);
  const [slots, setSlots] = useState<Slots>(NO_SLOTS);
  // Which slot letter drives the trigger. Starts null — nothing is preselected, because
  // SpeakWith's current `activeSlot` says where it is now, not which microphone should be
  // watched. The Watching switch stays refused until this is set and present.
  const [slot, setSlot] = useState<string | null>(null);
  const [setInput, setSetInput] = useState(false);
  const [app, setApp] = useState<AppCandidate | null>(null);
  // Overwritten by `startup` on the first turn; the literal only matters for the frames that
  // arrive before it resolves. Kept in step with `DEFAULT_THRESHOLD_DB` in `lib.rs`.
  const [thresholdDb, setThresholdDb] = useState(-100);
  const [soundHold, setSoundHold] = useState(0);
  const [silenceHold, setSilenceHold] = useState(2);
  // Starts true, matching the core: the window must never show "watching" before the user
  // has switched it on, or they would read a live take's end as this tool working correctly.
  const [paused, setPaused] = useState(true);
  const [levelMode, setLevelMode] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);

  // The window opened at this wall-clock moment, and frame stamps are milliseconds since the
  // core started — so a timestamp in the status line is this plus the stamp. A monotonic
  // stamp is what lets a late frame be dropped; converting it here keeps that property in the
  // core where it belongs.
  const launchedAt = useRef(Date.now());
  const lastTs = useRef(-1);
  // The slots the microphone menu was actually drawn from. React state would be a render
  // behind at the moment a row is clicked; this is not.
  const slotsAtOpen = useRef<Slots>(NO_SLOTS);
  const scroller = useRef<HTMLDivElement>(null);
  const measured = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let dead = false;
    void (async () => {
      try {
        const s = await invoke<Startup>("startup");
        if (dead) return;
        setDevices(s.devices);
        setApps(s.apps);
        setSlots(s.slots);
        slotsAtOpen.current = s.slots;
        setSlot(s.slot);
        // `monitored` is not mirrored into React state: it arrives on every frame from the
        // core, which `startup` has just seeded with the restored channels.
        setSetInput(s.setSpeakWithInput);
        setThresholdDb(s.thresholdDb);
        setSoundHold(s.soundHoldSec);
        setSilenceHold(s.silenceHoldSec);
        setPaused(s.paused);
        setLevelMode(s.speakwithLevelMode);
        // No `set_app_path` here any more: `startup` seeds the core with everything it
        // restored — app, slot, channels and the switch — before it returns. Sending it
        // again from here would be a second source of truth for the same values, and the
        // one that arrives later would win.
        if (s.selectedApp) setApp(s.selectedApp);
      } catch (e) {
        if (!dead) setError(String(e));
      }
    })();
    return () => {
      dead = true;
    };
  }, []);

  useEffect(() => {
    const stop = listen<LevelFrame>("level", (e) => {
      // Drop a frame that arrives out of order rather than drawing it: the stamp is
      // monotonic in the core, so this can only mean the event queue reordered.
      if (e.payload.ts < lastTs.current) return;
      lastTs.current = e.payload.ts;
      setFrame(e.payload);
    });
    return () => {
      void stop.then((f) => f());
    };
  }, []);

  const send = useCallback(async (cmd: string, args: Record<string, unknown>) => {
    try {
      await invoke(cmd, args);
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const onThreshold = useCallback((db: number) => {
    setThresholdDb(db);
    void send("set_threshold", { db });
  }, [send]);

  const onHolds = useCallback((sound: number, silence: number) => {
    setSoundHold(sound);
    setSilenceHold(silence);
    void send("set_holds", { soundSec: sound, silenceSec: silence });
  }, [send]);

  const chosenName = slotDevice(slots, slot);
  // The Watching gate, in one place, and it is `chosenName !== null` alone: a slot is chosen
  // and it is not empty. The core refuses exactly that case and no other.
  //
  // `slotReady` is NOT part of it. It reports whether the saved name was in the device list
  // read at launch, which is only refreshed when the microphone menu opens — so it stays
  // false after the receiver is powered on and would keep the switch disabled for no reason.
  // It drives the row note and nothing else; the live report is the status line, which says
  // "No microphone" until the stream binds.
  const slotReady = isConnected(devices, chosenName);
  const canWatch = chosenName !== null;
  // Empty when the slot is ready. Rendered under the row, never beside the popup: a blank
  // span is still a flex item, and `.row`'s gap is what made Microphone 10px shorter.
  const micNote =
    slot === null
      ? "Choose the microphone SpeakWith records with."
      : chosenName === null
        ? `Slot ${slot} is empty in SpeakWith — it falls back to the system default, which this tool cannot watch by name.`
        : slotReady
          ? ""
          : `${chosenName} is not connected.`;
  useAutoSize(measured, scroller, setError);

  const state = frame?.state ?? "noDevice";
  const channels = frame?.perChannel ?? [];
  const monitored = frame?.monitored ?? [0];
  const stale = state === "notDelivering";

  return (
    <div className="window">
      {/* The overlay title bar is transparent and the real title is hidden, so this is the
          window's only heading. It is draggable because an overlay title bar leaves no
          other grab area across most of the window's width. */}
      {/* The attribute sits on BOTH the bar and the heading, and the Settings button needs
          no exemption. Tauri's `drag.js` walks the composed path from the click target up and
          stops at the first clickable element — `BUTTON` is one — so a button inside a drag
          region blocks the drag and receives its own click. A bare (valueless) attribute also
          drags only on a DIRECT click on the element carrying it, which is why the heading
          needs its own: with the attribute on the header alone, as it was, the title text
          itself was not draggable. */}
      <header className="titlebar" data-tauri-drag-region>
        <h1 data-tauri-drag-region>SpeakWith Level Switch</h1>
        <button
          type="button"
          className="titlebar-action"
          aria-label="Settings"
          title="Settings"
          onClick={() => setSettingsOpen(true)}
        >
          {/* Six even teeth, centred in the box. A text gear shifts weight between macOS
              versions and sat off-centre beside the 13px heading. */}
          <svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true">
            <path
              fill="currentColor"
              fillRule="evenodd"
              d="M6.42 3.98L6.92 2.20A5.90 5.90 0 0 1 9.08 2.20L9.58 3.98A4.32 4.32 0 0 1 10.69 4.62L12.49 4.17A5.90 5.90 0 0 1 13.56 6.03L12.27 7.36A4.32 4.32 0 0 1 12.27 8.64L13.56 9.97A5.90 5.90 0 0 1 12.49 11.83L10.69 11.38A4.32 4.32 0 0 1 9.58 12.02L9.08 13.80A5.90 5.90 0 0 1 6.92 13.80L6.42 12.02A4.32 4.32 0 0 1 5.31 11.38L3.51 11.83A5.90 5.90 0 0 1 2.44 9.97L3.73 8.64A4.32 4.32 0 0 1 3.73 7.36L2.44 6.03A5.90 5.90 0 0 1 3.51 4.17L5.31 4.62A4.32 4.32 0 0 1 6.42 3.98ZM8.00 6.18A1.82 1.82 0 1 1 8.00 9.82A1.82 1.82 0 1 1 8.00 6.18Z"
            />
          </svg>
        </button>
      </header>

      {/* Everything between the title bar and the status line scrolls.
          `.window` is clamped to `100vh` and `body` is `overflow: hidden`, so without this
          anything past the window edge is not merely off-screen — it is UNREACHABLE, and the
          window is `resizable: false`. The content height is not fixed: up to four warning
          rows appear conditionally (SpeakWith's Level Mode on, or unreadable; a core notice;
          all-zero samples), and a fixed-height window can clip the status line and a
          warning with no way to see them. Raising the height only moves the cliff; this
          removes it. macOS overlay scrollbars stay invisible until used, so
          in the ordinary case the window looks exactly as before. */}
      <div className="scroll" ref={scroller}>
        <div className="scroll-inner" ref={measured}>

        <div className="rows">
          <div className="mic-block">
          <div className="row">
            <label className="row-label" htmlFor="mic">Microphone</label>
            {/* SpeakWith's two saved slots, and nothing else. The full CoreAudio list was the
                wrong question: this tool exists to drive SpeakWith, so metering an input
                SpeakWith will not be recording with is a meter that answers about the wrong
                microphone. The names are read from the chosen build's own defaults domain, so
                these rows say what SpeakWith itself would say. */}
            <PopupButton
              label="Microphone"
              items={micItems(slots)}
              selectedId={slot}
              placeholder="Choose…"
              onWillOpen={async () => {
                // Both lists, because the gate below compares one against the other: a slot
                // the user just changed inside SpeakWith and a receiver they just plugged in
                // are the same kind of staleness.
                setDevices(await invoke<string[]>("list_devices"));
                const fresh = await invoke<Slots>("read_slots", {
                  bundleId: app?.bundleId ?? null,
                });
                setSlots(fresh);
                slotsAtOpen.current = fresh;
                // Returned, not just stored: the menu is built from the render that is still
                // on screen, so a `setSlots` here would reach it one open late.
                return micItems(fresh);
              }}
              onSelect={(id) => {
                setSlot(id);
                // `slotsAtOpen`, not `slots`: the user clicked a row drawn from the values read
                // when the menu opened, and the device name sent to the core has to be the one
                // that row named.
                const name = slotDevice(slotsAtOpen.current, id);
                // The name goes with the letter. Re-reading it in the core would let the label
                // the user clicked and the device that opens drift apart across a slot edit.
                void send("set_slot", { slot: id, deviceName: name });
                // An empty slot leaves the core with no microphone, so it stops watching —
                // same mirror as the "Sends to" path above.
                if (name === null) setPaused(true);
              }}
              title={!frame?.device ? undefined : `Open: ${frame.device} at ${frame.sampleRate} Hz`}
              onError={setError}
            />
          </div>
            {/* Never silently disabled, and never silently fine either: the two reasons
                Watching is refused are different problems with different fixes, so they are
                different sentences. Omitted when the slot is ready, so the popup keeps the
                same width as Sends to. */}
            {micNote !== "" && <p className="mic-note">{micNote}</p>}
          </div>

          <div className="row">
            <label className="row-label">Sends to</label>
            <PopupButton
              label="Sends to"
              items={
                apps.length > 0
                  ? apps.map((a) => ({ id: a.path, label: a.name }))
                  : [{ id: "", label: "No SpeakWith found", enabled: false }]
              }
              selectedId={app?.path ?? null}
              placeholder="Choose…"
              onWillOpen={async () => setApps(await invoke<AppCandidate[]>("list_apps"))}
              onSelect={(path) => {
                const next = apps.find((a) => a.path === path);
                if (!next) return;
                setApp(next);
                void (async () => {
                  await send("set_app_path", {
                    path: next.path,
                    scheme: next.scheme,
                    bundleId: next.bundleId,
                  });
                  // A different build is a different defaults domain, so the same letter can
                  // name a different microphone — or none. The choice is cleared rather than
                  // carried over: silently re-pointing "Mic A" at another device would move
                  // the meter without the user touching the microphone row.
                  const fresh = await invoke<Slots>("read_slots", { bundleId: next.bundleId });
                  setSlots(fresh);
                  slotsAtOpen.current = fresh;
                  setSlot(null);
                  await send("set_slot", { slot: null, deviceName: null });
                  // The core stops watching when it is left with no microphone — otherwise it
                  // would open the system default and keep driving dictation from an input the
                  // user never chose. Mirror that here, or the switch lies.
                  setPaused(true);
                })();
              }}
              // The resolved path on hover. Two installed builds can share one bundle
              // identifier, so the path is the only thing that distinguishes them — and
              // the user has to be able to see which one they picked.
              title={!app ? undefined : `${app.path}\n${app.scheme}://live-dictation/…`}
              onError={setError}
            />
          </div>
        </div>

        <ChannelRows
          channels={channels}
          monitored={monitored}
          stale={stale}
          onChange={(next) => void send("set_channels", { channels: next })}
        />

        <div className="rows">
          <div className="row row-slider">
            <label className="row-label">Threshold</label>
            <div className="row-control">
              <ThresholdSlider
                valueDb={thresholdDb}
                floorDb={frame?.floorDb ?? null}
                speechDb={frame?.speechDb ?? null}
                onChange={onThreshold}
              />
            </div>
            <span className="row-value">{thresholdDb.toFixed(1)} dBFS</span>
          </div>

          {/* Each row reads as one sentence: label, number, then the words that say what the
              number is counted from. "Start after 0.0 s" / "Stop after 2.0 s" was the first
              attempt and it never said after *what*. */}
          <div className="row">
            <label className="row-label">Start dictating</label>
            <HoldField
              label="Start dictating this many seconds after you start speaking"
              valueSec={soundHold}
              suffix="s after you start speaking"
              onChange={(s) => onHolds(s, silenceHold)}
            />
          </div>
          <div className="row">
            <label className="row-label">Stop dictating</label>
            <HoldField
              label="Stop dictating this many seconds after you stop speaking"
              valueSec={silenceHold}
              suffix="s after you stop speaking"
              onChange={(s) => onHolds(soundHold, s)}
            />
          </div>
          <p className="holds-help">
            Leave the first at 0 to start the moment you speak. A longer stop time lets you
            pause mid-sentence without ending the take.
          </p>

          {/* "SpeakWith mic", not "Set SpeakWith's input": the label column is a fixed 96px,
              and the long form wrapped to three lines — which is what pushed the status footer
              out of a window that cannot be resized. The full sentence lives in the switch's
              accessible label and in the note. */}
          <div className="row">
            <label className="row-label">SpeakWith mic</label>
            <Switch
              label="Make the chosen slot SpeakWith's input when the level goes up"
              checked={setInput}
              onChange={(on) => {
                setSetInput(on);
                void send("set_speakwith_input", { enabled: on });
              }}
            />
            <span className="row-note">
              {setInput
                ? "On — the chosen slot becomes SpeakWith's microphone, then dictation starts. Quiet and Pause leave it alone, and stopping does not put the previous one back."
                : "Off — SpeakWith keeps whichever microphone it is already on."}
            </span>
          </div>

          <div className="row">
            <label className="row-label">Watching</label>
            <Switch
              label="Watch the level and drive dictation"
              checked={!paused}
              disabled={paused && !canWatch}
              onChange={(on) => {
                // Awaited, and the switch only moves if the core accepted it. The gate lives
                // there too, so an optimistic flip here would show "watching" while the core
                // was still paused — the one lie this window is not allowed to tell.
                void (async () => {
                  try {
                    await invoke("pause", { paused: !on });
                    setPaused(!on);
                    setError(null);
                  } catch (e) {
                    setError(String(e));
                  }
                })();
              }}
            />
            <span className="row-note">
              {!canWatch && paused
                ? "Choose Mic A or Mic B above first."
                : paused
                  ? "Off — the meter keeps moving, SpeakWith is left alone. Set the threshold first, then switch on."
                  : "On — starts and stops SpeakWith's dictation, and comes back on at the next launch, whether or not the microphone is plugged in yet. A take already running is left alone until the level next drops and rises."}
            </span>
          </div>
        </div>

        {/* Nothing is ever silently disabled. SpeakWith's own hands-free Level Mode holds the
            microphone in standby, where a `start` is a swallowed no-op — so this tool would
            move its meter and change nothing. One inline row, not a modal. */}
        {levelMode === true && (
          <div className="warning" role="status">
            SpeakWith's own hands-free <strong>Level Mode</strong> is on. It parks the microphone
            in standby, where a start command is ignored — switch it off in SpeakWith's settings
            or this tool will have no effect.
          </div>
        )}
        {levelMode === null && (
          <div className="warning warning-quiet" role="status">
            Could not read SpeakWith's preferences, so it is unknown whether its own Level Mode
            is on. If nothing happens when the meter crosses the threshold, check that first.
          </div>
        )}
        {frame?.notice && (
          <div className="warning" role="status">{frame.notice}</div>
        )}
        {/* Every sample exactly zero has two causes and the less obvious one is far more
            likely on a first run: when macOS denies or has not yet been asked for microphone
            access, CoreAudio delivers zeros rather than an error, so this looks identical to a
            switched-off transmitter. Permission is named first because it is the one the user
            cannot diagnose by looking at their hardware. */}
        {frame?.allZero && !stale && state !== "quiet" && state !== "quietHold" && (
          <div className="warning" role="status">
            The microphone is open but every sample is exactly zero. Either macOS has not granted
            this app microphone access — check Privacy &amp; Security → Microphone in System
            Settings — or the transmitter is switched off.
          </div>
        )}
        {error && <div className="warning" role="alert">{error}</div>}
        </div>
      </div>

      <footer className="status">
        <span className="status-dot" data-state={state} aria-hidden="true" />
        <span className="status-text">
          {STATUS[state]}
          {state !== "quiet" &&
            state !== "quietHold" &&
            frame?.lastVerb &&
            frame.lastVerbTs !== null && (
            <span className="status-detail">
              {" "}— sent {frame.lastVerb} at {clock(frame.lastVerbTs, launchedAt.current)}
            </span>
          )}
        </span>
        <span className="status-level">{formatDb(frame?.activityDb ?? null)}</span>
      </footer>

      {/* Outside `.scroll` on purpose: the auto-sizer measures `.scroll-inner`, so a sheet
          inside it would resize the window as it opened and closed. */}
      {settingsOpen && <SettingsSheet onClose={() => setSettingsOpen(false)} />}
    </div>
  );
}
