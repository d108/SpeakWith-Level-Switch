/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

// Window sizing, and nothing else. `App.tsx` calls this once with the two elements it
// measures; no trigger state passes through here.

import { useEffect } from "react";
import type { RefObject } from "react";
import { LogicalSize } from "@tauri-apps/api/dpi";
import { getCurrentWindow } from "@tauri-apps/api/window";

/** Kept in step with `width` in `tauri.conf.json`; only the height is ever computed. */
const WINDOW_WIDTH = 520;
/** Never shrink past the point where the controls stop being usable, whatever a layout
 *  glitch reports. A measurement of 0 during a reflow would otherwise collapse the window. */
const MIN_WINDOW_HEIGHT = 320;

/**
 * Size the window to its content — until the user takes over.
 *
 * The height is not a constant anyone can pick: up to four warning rows appear and disappear
 * at runtime (SpeakWith's Level Mode on or unreadable, a core notice, all-zero samples), the
 * notes under the two switches change length with their state, and the microphone row grows a
 * sentence when a slot is unset or missing. A fixed height is therefore wrong in both
 * directions at different moments — clipped when the warnings are up, and a band of dead
 * space above the status line when they are not.
 *
 * **What is measured, and why it is not the window.** `.window` is `height: 100vh`, so its box
 * only ever reports the viewport back. The measurement is `.scroll-inner`, whose height is the
 * content's own and does not change when the window is dragged. The difference between that
 * and `.scroll`'s visible height is the overflow, and the window's inner height plus that
 * overflow is the height at which nothing is cut off.
 *
 * **Three jobs, and only one of them stops.**
 * - The *minimum* height is always kept at the content height, so the window can never be
 *   dragged smaller than what it has to show, and it grows on its own when a warning appears.
 * - The *width* is pinned (min = max), so the drag handle resizes vertically only. The layout
 *   is built for one column at one width; letting it stretch buys nothing and breaks the row
 *   label alignment.
 * - The *height* is set to the content height only while the user has not resized by hand.
 *   The moment a resize arrives that this code did not ask for, that stops for the rest of the
 *   session: a window dragged taller on purpose must not snap shut the next time a warning
 *   row clears. The minimum keeps protecting them either way.
 */
export function useAutoSize(
  inner: RefObject<HTMLDivElement | null>,
  scroller: RefObject<HTMLDivElement | null>,
  onError: (m: string) => void,
) {
  useEffect(() => {
    const innerEl = inner.current;
    const scrollEl = scroller.current;
    if (!innerEl || !scrollEl) return;

    const win = getCurrentWindow();
    const ceiling = Math.max(MIN_WINDOW_HEIGHT, window.screen.availHeight - 48);
    let scale = 1;
    let userResized = false;
    let lastSet = -1;
    let failed = false;
    let disposed = false;
    let stopListening: (() => void) | undefined;

    const report = (e: unknown) => {
      // Once, not per frame. Without the `allow-set-*-size` permissions these reject
      // silently and the window simply keeps its launch height — the same no-error-anywhere
      // failure the menu permission has.
      if (failed) return;
      failed = true;
      onError(`Could not size the window: ${String(e)}`);
    };

    const apply = () => {
      if (disposed) return;
      const overflow = innerEl.getBoundingClientRect().height - scrollEl.clientHeight;
      const wanted = Math.ceil(window.innerHeight + overflow);
      const next = Math.min(Math.max(wanted, MIN_WINDOW_HEIGHT), ceiling);
      if (next === lastSet) return;
      lastSet = next;
      // The floor first: if the window is about to grow, raising the minimum is what makes
      // macOS grow it even when the user owns the height.
      win.setMinSize(new LogicalSize(WINDOW_WIDTH, next)).catch(report);
      win.setMaxSize(new LogicalSize(WINDOW_WIDTH, ceiling)).catch(report);
      if (!userResized) {
        win.setSize(new LogicalSize(WINDOW_WIDTH, next)).catch(report);
      }
    };

    void (async () => {
      try {
        scale = await win.scaleFactor();
        const unlisten = await win.onResized(({ payload }) => {
          // Our own `setSize` lands here too, reporting the height we just asked for. Only a
          // height we did NOT ask for is the user on the drag handle. The 2 px tolerance is
          // for the physical→logical rounding, not slack.
          const logical = Math.round(payload.height / scale);
          if (lastSet >= 0 && Math.abs(logical - lastSet) > 2) userResized = true;
        });
        if (disposed) unlisten();
        else stopListening = unlisten;
      } catch (e) {
        // A missing listener only costs the hand-off: auto-size keeps working, and a manual
        // drag would be undone by the next content change. Worth saying out loud.
        report(e);
      }
      apply();
    })();

    const observer = new ResizeObserver(apply);
    observer.observe(innerEl);
    return () => {
      disposed = true;
      observer.disconnect();
      stopListening?.();
    };
  }, [inner, scroller, onError]);
}
