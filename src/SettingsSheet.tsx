/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

// The Settings sheet. One row today: whether macOS opens this app at login.
//
// **A sheet, not another row on the meter.** The window's scrolling pane is already four
// conditional warning rows and a footer deep, and it lost that footer once by growing
// (see `useAutoSize` in `App.tsx`). More to the point, "start at login" is not a
// trigger setting: it is not measured against the meter, it does not change what any control
// on that pane does, and it is the one value here that lives in the operating system rather
// than in `level_trigger.json`.
//
// It is rendered OUTSIDE `.scroll`, so the auto-sizer — which measures `.scroll-inner` — does
// not see it and the window does not resize itself when the sheet opens.

import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import { Switch } from "./controls/Switch";

interface Props {
  onClose: () => void;
}

export function SettingsSheet({ onClose }: Props) {
  // `null` is "not read yet / could not be read", which is drawn as off-and-disabled rather
  // than as a confident "off". The same asymmetry as the Level Mode row: a wrong "off" sends
  // the user looking for a setting that is actually in force.
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // The OS is the source of truth, every time. A login item can be removed in System
  // Settings → General → Login Items without this app ever running, so the answer is asked
  // for when the sheet opens and again after each toggle — never remembered in the settings
  // file, which would then describe a registration that no longer exists.
  const refresh = useCallback(async () => {
    try {
      setEnabled(await invoke<boolean>("autostart_enabled"));
      setError(null);
    } catch (e) {
      setEnabled(null);
      setError(`Could not read the login item: ${String(e)}`);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const toggle = (on: boolean) => {
    setBusy(true);
    void (async () => {
      try {
        // The command answers with what the OS reports *after* the change, not with what was
        // asked for, so the switch follows the registration rather than the request.
        setEnabled(await invoke<boolean>("set_autostart", { enabled: on }));
        setError(null);
      } catch (e) {
        // Unlike a preferences write, this failure is worth interrupting for: the user asked
        // for the app to open at login and it will not.
        setError(
          `Could not ${on ? "add" : "remove"} the login item: ${String(e)}`,
        );
        await refresh();
      } finally {
        setBusy(false);
      }
    })();
  };

  return (
    <div className="sheet-backdrop" onMouseDown={onClose}>
      {/* The sheet swallows the click that would otherwise reach the backdrop and close it. */}
      <div
        className="sheet"
        role="dialog"
        aria-modal="true"
        aria-label="Settings"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <span className="sheet-grabber" aria-hidden="true" />
        <h2 className="sheet-title">Settings</h2>

        <div className="sheet-row">
          <Switch
            label="Open SpeakWith Level Switch when you log in"
            checked={enabled === true}
            disabled={enabled === null || busy}
            onChange={toggle}
          />
          <span className="sheet-row-text">
            <span className="sheet-row-label">Start at login</span>
            <span className="sheet-row-note">
              Opens SpeakWith Level Switch when you log in.
            </span>
          </span>
        </div>

        {error && (
          <div className="warning" role="alert">
            {error}
          </div>
        )}

        <div className="sheet-actions">
          <button type="button" className="sheet-done" onClick={onClose}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
}
