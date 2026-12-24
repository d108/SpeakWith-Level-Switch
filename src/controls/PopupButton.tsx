/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

// A popup button that opens a **real NSMenu**.
//
// This is the cheapest native-looking win in the whole window, and the one control a web
// imitation never gets right: an HTML `<select>` on macOS renders as a web control with web
// focus rings, and a hand-drawn dropdown list gets the corner radius, the inset shadow, the
// checkmark column and the scroll behaviour subtly wrong. `Menu.popup()` from
// `@tauri-apps/api/menu` hands the job to AppKit, so the list is the same object System
// Settings uses. Only the *button* is ours.

import { useCallback, useRef, useState } from "react";
import { Menu } from "@tauri-apps/api/menu";
import { LogicalPosition } from "@tauri-apps/api/dpi";

export interface PopupItem {
  id: string;
  label: string;
  /** Shown greyed and unselectable — used for "no devices found". */
  enabled?: boolean;
}

interface Props {
  label: string;
  items: PopupItem[];
  selectedId: string | null;
  placeholder: string;
  onSelect: (id: string) => void;
  /** Called before the menu opens, so a device list can be re-read first.
   *
   *  **Return the fresh rows if it re-read any.** `show` captured `items` from the render
   *  that is still on screen, and a `setState` inside `onWillOpen` cannot re-enter this
   *  closure — so a menu built from `items` after an await shows the values from *before*
   *  it, one open late. That is cosmetic for a device list and not for these rows: the
   *  label the user clicks carries the device name sent to the core, so a stale row would
   *  hand it a microphone the slot no longer names. */
  onWillOpen?: () => void | PopupItem[] | Promise<void | PopupItem[]>;
  /** Native tooltip; used to show a resolved app path. */
  title?: string;
  /** Surfaces a rejection from the menu APIs. A missing `core:menu` permission makes
   *  `Menu.new` / `popup` reject, and without this the button would do nothing with no error
   *  anywhere — the exact silent failure this window is not allowed to have. */
  onError?: (message: string) => void;
}

export function PopupButton({
  label,
  items,
  selectedId,
  placeholder,
  onSelect,
  onWillOpen,
  title,
  onError,
}: Props) {
  const ref = useRef<HTMLButtonElement>(null);
  const [isOpen, setIsOpen] = useState(false);
  const selected = items.find((i) => i.id === selectedId);

  const show = useCallback(async () => {
    try {
      const refreshed = onWillOpen ? await onWillOpen() : undefined;
      const rows = refreshed ?? items;
      const el = ref.current;
      if (!el) return;
      const menu = await Menu.new({
        items: rows.map((item) => ({
          id: item.id,
          text: item.label,
          enabled: item.enabled !== false,
          // The checkmark column: a popup button's menu marks the current value, and its
          // absence is one of those details that reads as "not quite right" without the
          // reader being able to say why.
          checked: item.id === selectedId,
          action: () => onSelect(item.id),
        })),
      });
      setIsOpen(true);
      const rect = el.getBoundingClientRect();
      // Anchored to the control's own bottom-left, the way AppKit anchors a popup button's
      // menu — not at the pointer, which is where a context menu would open.
      await menu.popup(new LogicalPosition(rect.left, rect.bottom));
    } catch (e) {
      onError?.(`Could not open the ${label} menu: ${String(e)}`);
    } finally {
      setIsOpen(false);
    }
  }, [items, selectedId, onSelect, onWillOpen, onError, label]);

  return (
    <button
      ref={ref}
      type="button"
      className="popup"
      data-open={isOpen || undefined}
      onClick={() => void show()}
      title={title}
      // VoiceOver reads the row's label and the current value together; without the explicit
      // label it would announce only "button".
      aria-label={`${label}: ${selected?.label ?? placeholder}`}
      aria-haspopup="menu"
      aria-expanded={isOpen}
    >
      <span className="popup-value" data-placeholder={!selected || undefined}>
        {selected?.label ?? placeholder}
      </span>
      <span className="popup-chevron" aria-hidden="true">
        <svg width="8" height="12" viewBox="0 0 8 12">
          <path d="M1 4.6 4 1.6l3 3" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M1 7.4 4 10.4l3-3" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </span>
    </button>
  );
}
