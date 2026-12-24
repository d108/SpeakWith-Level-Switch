/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

// The threshold slider — and the two annotations that make the number choosable.
//
// A bare slider from −90 to 0 asks the user to know what a dBFS is. This one is marked with
// **their own measured numbers**: the 10th percentile of the last minute ("your floor") and
// the 90th ("you speak"), both computed in the Rust core. A threshold set between those two
// marks works; one set outside them cannot. That is the whole README, rendered.
//
// Hand-built rather than `<input type="range">`: the native range control on macOS has a web
// track and a web thumb, and it is the single most recognisable "this is a web page" tell in
// a settings-shaped window. Keyboard support is implemented explicitly below because that is
// what we gave up by not using the native input.

import { useCallback, useRef } from "react";
import { METER_MAX_DB, METER_MIN_DB, meterFraction } from "../types";

interface Props {
  valueDb: number;
  floorDb: number | null;
  speechDb: number | null;
  onChange: (db: number) => void;
}

export function ThresholdSlider({ valueDb, floorDb, speechDb, onChange }: Props) {
  const trackRef = useRef<HTMLDivElement>(null);

  const dbAtClientX = useCallback((clientX: number): number => {
    const el = trackRef.current;
    if (!el) return valueDb;
    const rect = el.getBoundingClientRect();
    const f = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    return Math.round((METER_MIN_DB + f * (METER_MAX_DB - METER_MIN_DB)) * 10) / 10;
  }, [valueDb]);

  const onPointerDown = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    // Pointer capture, not a window-level mousemove listener: dragging past the window edge
    // must keep tracking, and the listener must die with the gesture even if the pointer is
    // released over a different element.
    el.setPointerCapture(e.pointerId);
    onChange(dbAtClientX(e.clientX));
  }, [dbAtClientX, onChange]);

  const onPointerMove = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
    onChange(dbAtClientX(e.clientX));
  }, [dbAtClientX, onChange]);

  const onKeyDown = useCallback((e: React.KeyboardEvent<HTMLDivElement>) => {
    // 1 dB with an arrow, 5 with Shift, ends with Home/End. The step sizes a System Settings
    // slider uses: one that is meaningful and one that crosses the range in a few presses.
    const step = e.shiftKey ? 5 : 1;
    let next: number | null = null;
    if (e.key === "ArrowLeft" || e.key === "ArrowDown") next = valueDb - step;
    else if (e.key === "ArrowRight" || e.key === "ArrowUp") next = valueDb + step;
    else if (e.key === "Home") next = METER_MIN_DB;
    else if (e.key === "End") next = METER_MAX_DB;
    if (next === null) return;
    e.preventDefault();
    onChange(Math.max(METER_MIN_DB, Math.min(METER_MAX_DB, next)));
  }, [valueDb, onChange]);

  const fraction = meterFraction(valueDb);

  // Both captions used to share one row under the track, each centred on its own tick. The
  // two numbers are percentiles of the same minute of audio, so they legally sit a few dB
  // apart — and at ~2.5 px per dB across a 520 pt window an 8 dB gap is about 20 px, far
  // narrower than either caption, so they painted on top of each other. Opposite sides of
  // the track is the fix; a longer track could not have been one.
  //
  // Anchoring is `-f * 100%` of the caption's own width rather than a flat `-50%`: that is
  // centred at mid-track, left-aligned at the far left and right-aligned at the far right,
  // so a caption can never leave the window and needs no measuring. The tick stays on the
  // true fraction either way — only the words slide inward.
  const markStyle = (db: number) => {
    const f = meterFraction(db);
    return { left: `${f * 100}%`, transform: `translateX(${-f * 100}%)` };
  };

  // Both or neither: a single caption would read as the only number that matters.
  const measured = floorDb !== null && speechDb !== null;

  return (
    <div className="slider-group">
      {/* Rendered even while pending, so the row's height — and the label and the readout
          beside it — do not jump when the estimates arrive. */}
      <div className="slider-marks marks-above">
        {measured && floorDb !== null && (
          <span className="mark" style={markStyle(floorDb)}>
            your floor {floorDb.toFixed(0)}
          </span>
        )}
      </div>
      <div
        ref={trackRef}
        className="slider"
        role="slider"
        tabIndex={0}
        aria-label="Threshold"
        aria-valuemin={METER_MIN_DB}
        aria-valuemax={METER_MAX_DB}
        aria-valuenow={valueDb}
        aria-valuetext={`${valueDb.toFixed(1)} decibels full scale`}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onKeyDown={onKeyDown}
      >
        <div className="slider-track" aria-hidden="true">
          <div className="slider-fill" style={{ width: `${fraction * 100}%` }} />
        </div>
        {/* Each tick crosses the track and then reaches up or down to its own caption, so the
            words are tied to a dB position rather than floating near one. */}
        {floorDb !== null && (
          <div
            className="slider-tick slider-tick-above"
            style={{ left: `${meterFraction(floorDb) * 100}%` }}
            aria-hidden="true"
          />
        )}
        {speechDb !== null && (
          <div
            className="slider-tick slider-tick-below"
            style={{ left: `${meterFraction(speechDb) * 100}%` }}
            aria-hidden="true"
          />
        )}
        <div className="slider-knob" style={{ left: `${fraction * 100}%` }} aria-hidden="true" />
      </div>
      <div className="slider-marks marks-below">
        {measured && speechDb !== null ? (
          <span className="mark" style={markStyle(speechDb)}>
            you speak {speechDb.toFixed(0)}
          </span>
        ) : (
          <span className="mark-pending">measuring your microphone…</span>
        )}
      </div>
    </div>
  );
}
