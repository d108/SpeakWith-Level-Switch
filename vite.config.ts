/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Deliberately minimal: no router, no component library, no CSS framework — React plus
// Tauri's dev-server contract and nothing else. Every control in this window is
// hand-authored, because a web UI kit is the single clearest tell that a Mac app is not one.
export default defineConfig({
  plugins: [react()],
  // Fixed, and `strictPort` so a port clash fails loudly instead of starting Vite somewhere
  // `devUrl` in tauri.conf.json is not looking.
  server: { port: 5173, strictPort: true },
  build: { outDir: "dist", emptyOutDir: true, target: "safari16" },
  clearScreen: false,
});
