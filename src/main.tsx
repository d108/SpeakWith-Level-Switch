/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "./App";
import "./styles.css";

// The WebKit context menu ("Reload", "Inspect Element") is one of the loudest tells that a
// window is a web view, and in a shipped build it is also a way to reload the page out from
// under the audio thread's listener. Suppressed in release only — in development it is the
// inspector.
if (import.meta.env.PROD) {
  document.addEventListener("contextmenu", (e) => e.preventDefault());
  // Dragging a label out of the window leaves a ghost image. Native controls do not do this.
  document.addEventListener("dragstart", (e) => e.preventDefault());
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
