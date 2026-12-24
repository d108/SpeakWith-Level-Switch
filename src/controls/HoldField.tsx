/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

// A seconds field with a stepper, for the two holds.
//
// A plain `<input type="number">` brings WebKit's own spinner, which is the wrong shape and
// the wrong size on macOS, so the stepper is drawn and the input is `type="text"` with its
// own parsing. The input keeps the user's raw string while they type — committing on every
// keystroke would rewrite "1." to "1" under the caret, which is the sort of fight with a text
// field that makes an app feel hostile.

import { useEffect, useState } from "react";

interface Props {
  /** For VoiceOver. Spoken, so it is a phrase and not a column heading. */
  label: string;
  valueSec: number;
  onChange: (sec: number) => void;
  max?: number;
  /** The words that finish the sentence the row starts, e.g. "after you stop speaking".
   *  The number alone is not self-explanatory — "Stop after 2.0 s" never says after *what* —
   *  and a user who has to ask is a user the label failed. */
  suffix?: string;
}

export function HoldField({ label, valueSec, onChange, max = 60, suffix }: Props) {
  const [text, setText] = useState(valueSec.toFixed(1));

  // Follow the authoritative value when it changes from outside (startup, a reset), but never
  // while the field is focused — that is the caret fight above.
  useEffect(() => {
    setText((prev) => {
      const parsed = Number.parseFloat(prev);
      return Number.isFinite(parsed) && Math.abs(parsed - valueSec) < 0.05
        ? prev
        : valueSec.toFixed(1);
    });
  }, [valueSec]);

  const commit = (raw: string) => {
    const parsed = Number.parseFloat(raw);
    const next = Number.isFinite(parsed) ? Math.max(0, Math.min(max, parsed)) : valueSec;
    setText(next.toFixed(1));
    onChange(next);
  };

  const bump = (delta: number) => {
    const next = Math.max(0, Math.min(max, Math.round((valueSec + delta) * 10) / 10));
    setText(next.toFixed(1));
    onChange(next);
  };

  return (
    <span className="hold-field">
      <input
        className="hold-input"
        type="text"
        inputMode="decimal"
        value={text}
        aria-label={`${label} in seconds`}
        onChange={(e) => setText(e.target.value)}
        onBlur={(e) => commit(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            commit((e.target as HTMLInputElement).value);
            (e.target as HTMLInputElement).blur();
          } else if (e.key === "ArrowUp") {
            e.preventDefault();
            bump(0.1);
          } else if (e.key === "ArrowDown") {
            e.preventDefault();
            bump(-0.1);
          }
        }}
      />
      <span className="hold-unit" aria-hidden="true">s</span>
      <span className="stepper">
        <button
          type="button"
          className="stepper-half"
          aria-label={`Increase ${label}`}
          onClick={() => bump(0.1)}
        >
          <svg width="7" height="4" viewBox="0 0 7 4" aria-hidden="true">
            <path d="M0.5 3.5 3.5 0.5l3 3" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
          </svg>
        </button>
        <button
          type="button"
          className="stepper-half"
          aria-label={`Decrease ${label}`}
          onClick={() => bump(-0.1)}
        >
          <svg width="7" height="4" viewBox="0 0 7 4" aria-hidden="true">
            <path d="M0.5 0.5 3.5 3.5l3-3" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
          </svg>
        </button>
      </span>
      {suffix && <span className="hold-suffix">{suffix}</span>}
    </span>
  );
}
