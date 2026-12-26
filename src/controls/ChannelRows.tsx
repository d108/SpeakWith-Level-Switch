/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

// The channel rows — the headline feature of this window, not a settings detail.
//
// Timecode is the central fact about some radio receivers: one channel can carry a
// continuous loud tone. Monitor it and the level never falls,
// so dictation never stops, and nothing on screen says why. So the channels are not hidden
// behind a `--channels` flag: each one gets a row, a live bar, its own number, and — when the
// core has decided it — the word "timecode" where a user cannot miss it.
//
// A radio group, not checkboxes, because one channel is the right answer almost always and a
// multi-select invites exactly the mistake above. Holding ⌘ adds a channel for the rare
// genuine two-microphone case; that is discoverable from the row's own help text.

import type { ChannelLevel } from "../types";
import { formatDb, meterFraction } from "../types";

interface Props {
  channels: ChannelLevel[];
  monitored: number[];
  /** `true` while the device delivered nothing — the bars are stale, not quiet. */
  stale: boolean;
  onChange: (next: number[]) => void;
}

export function ChannelRows({ channels, monitored, stale, onChange }: Props) {
  if (channels.length === 0) {
    return <div className="channel-empty">No channels — nothing is open yet.</div>;
  }

  const toggle = (ch: number, additive: boolean) => {
    if (!additive) {
      onChange([ch]);
      return;
    }
    const set = new Set(monitored);
    if (set.has(ch)) {
      // Never leave nothing monitored: with an empty set there is no activity level at all
      // and the trigger silently stops deciding.
      if (set.size === 1) return;
      set.delete(ch);
    } else {
      set.add(ch);
    }
    onChange([...set].sort((a, b) => a - b));
  };

  return (
    <div
      className="channels"
      role="radiogroup"
      aria-label="Channels that trigger dictation"
      data-stale={stale || undefined}
    >
      {channels.map((c, ch) => {
        const on = monitored.includes(ch);
        return (
          <button
            key={ch}
            type="button"
            role="radio"
            aria-checked={on}
            aria-label={
              `Channel ${ch}, ${formatDb(c.rms_db)}` +
              (c.timecode ? ", looks like timecode" : "") +
              (on ? ", triggers dictation" : "")
            }
            className="channel-row"
            onClick={(e) => toggle(ch, e.metaKey)}
          >
            <span className="radio" data-on={on || undefined} aria-hidden="true" />
            <span className="channel-name">Channel {ch}</span>
            <span className="channel-bar" aria-hidden="true">
              <span
                className="channel-bar-fill"
                data-timecode={c.timecode || undefined}
                style={{ width: `${meterFraction(c.rms_db) * 100}%` }}
              />
              <span
                className="channel-bar-peak"
                style={{ left: `${meterFraction(c.peak_db) * 100}%` }}
              />
            </span>
            <span className="channel-db">{formatDb(c.rms_db)}</span>
            {c.timecode && (
              <span className="channel-flag">timecode — constant, not speech</span>
            )}
          </button>
        );
      })}
      <p className="channels-help">
        The ticked channel decides when dictation starts and stops. Hold ⌘ to add a second.
      </p>
    </div>
  );
}
