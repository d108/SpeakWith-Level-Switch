/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

// The wire shapes the Rust core emits. Hand-mirrored from `src-tauri/src/protocol.rs`
// (`LevelFrame`, `TriggerState`) and `src-tauri/src/meter.rs` (`ChannelLevel`), which
// serialize with `rename_all = "camelCase"`.
//
// The UI holds **no trigger state of its own**: every field below is read, never derived and
// never cached across frames. That is what makes a window reload harmless — there is nothing
// here that could fall out of step with the latch.

export type TriggerState =
  | "paused"
  /** The microphone is closed because the Mac went quiet — displays asleep, system sleeping,
   *  or a sleep script asked. Not the same as `paused`, which keeps the meter running. */
  | "quiet"
  /** Quiet was requested, but a take is still running, so the input stays open until it ends. */
  | "quietHold"
  | "noDevice"
  | "notDelivering"
  | "listening"
  | "rising"
  | "dictating"
  | "falling";

export type Verb = "start" | "power-off";

export interface ChannelLevel {
  rms_db: number;
  peak_db: number;
  /** Loud and unchanging over the last three seconds: timecode, not a voice. */
  timecode: boolean;
}

export interface LevelFrame {
  ts: number;
  perChannel: ChannelLevel[];
  monitored: number[];
  /** `null` for a dead interval — the device delivered nothing. Not the same as silence. */
  activityDb: number | null;
  state: TriggerState;
  thresholdDb: number;
  device: string | null;
  sampleRate: number;
  allZero: boolean;
  floorDb: number | null;
  speechDb: number | null;
  lastVerb: Verb | null;
  lastVerbTs: number | null;
  notice: string | null;
}

export interface AppCandidate {
  path: string;
  name: string;
  scheme: string;
  /** The bundle identifier, which is also the defaults domain its microphone slots live in.
   *  `null` for a bundle whose `Info.plist` would not parse. */
  bundleId: string | null;
}

/**
 * SpeakWith's two saved microphone slots, read from the chosen build's defaults domain.
 *
 * A slot is `null` when SpeakWith has nothing saved there. Inside SpeakWith that means
 * "system default", which is a real setting there and no answer here — this tool has to open
 * a *named* device to meter it, so an empty slot can never satisfy the Watching gate.
 */
export interface Slots {
  slotA: string | null;
  slotB: string | null;
  /** Which slot SpeakWith has active right now. `null` when the key could not be read. */
  active: string | null;
}

export interface Startup {
  devices: string[];
  apps: AppCandidate[];
  /** The app the picker opens on: the one saved from last time if it is still installed,
   *  otherwise the ordinary default pick. */
  selectedApp: AppCandidate | null;
  /** The selected app's saved slots — these ARE the microphone menu. */
  slots: Slots;
  /** The slot chosen last time, or `null` on a first run — nothing is preselected for a user
   *  who has never chosen, because which microphone should drive the trigger is a choice and
   *  SpeakWith's `activeSlot` is only where it happens to be now. The letter is what was
   *  saved; the name beside it is resolved fresh, since it can change inside SpeakWith. */
  slot: string | null;
  deviceName: string | null;
  thresholdDb: number;
  soundHoldSec: number;
  silenceHoldSec: number;
  monitored: number[];
  /** Whether the core is paused once `startup` has finished seeding it. No longer always
   *  true: Watching is remembered, and restored when the saved slot's microphone is
   *  connected. What makes that safe is in the core — `Latch::tick` ignores a level that was
   *  already up at process start, so launching never claims a take from a level that is
   *  already up; at the default −100 dBFS, which sits under the microphone's floor, nothing
   *  is claimed at all until the threshold is raised. An unconnected or empty slot still
   *  opens paused. */
  paused: boolean;
  /** The "Set SpeakWith's input" switch. Off — on, this tool moves which microphone
   *  SpeakWith records with, and that change outlives the take.
   *
   *  The Rust field is `set_speakwith_input`, which `rename_all = "camelCase"` turns into
   *  `setSpeakwithInput` — lowercase `w`. It carries an explicit `#[serde(rename)]` to this
   *  spelling, because reading the other one silently yielded `undefined` and opened the
   *  switch off over a saved `true`. Do not "fix" either side alone. */
  setSpeakWithInput: boolean;
  /** `null` means "could not read SpeakWith's preferences", which is reported as unknown
   *  rather than as off — a confident wrong "off" would cost the user an afternoon. */
  speakwithLevelMode: boolean | null;
}

/**
 * The meter's and the slider's shared range.
 *
 * −120 is the core's own clamp floor (`meter::DB_FLOOR`), and the range has to reach it
 * because the default threshold is −100: a slider that stopped at −90, as this one first did,
 * could not represent the value the tool actually starts with, so the knob would sit pinned at
 * the left end showing a number it was not set to.
 */
export const METER_MIN_DB = -120;
export const METER_MAX_DB = 0;

/** Where a dB value sits in the meter, 0…1. */
export function meterFraction(db: number): number {
  const f = (db - METER_MIN_DB) / (METER_MAX_DB - METER_MIN_DB);
  return Math.max(0, Math.min(1, f));
}

/** One dB value, formatted the way the CLI formats it, so the two can be compared directly. */
export function formatDb(db: number | null | undefined): string {
  if (db === null || db === undefined) return "—";
  if (db <= -120) return "silent";
  return `${db.toFixed(1)} dBFS`;
}
