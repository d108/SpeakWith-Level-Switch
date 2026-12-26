/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

// A macOS-style switch.
//
// Hand-built rather than `<input type="checkbox">` because the native web checkbox on macOS
// is a square box with a web focus ring, and `appearance: switch` is not a thing WebKit gives
// you. It stays a real `<button role="switch">` underneath, so the keyboard and VoiceOver
// behaviour is the browser's and not a re-implementation.

interface Props {
  label: string;
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
}

export function Switch({ label, checked, onChange, disabled }: Props) {
  return (
    <button
      type="button"
      role="switch"
      className="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    >
      <span className="switch-track" aria-hidden="true">
        <span className="switch-knob" />
      </span>
    </button>
  );
}
