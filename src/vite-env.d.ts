/*
 * SPDX-License-Identifier: MIT
 * ©2026–Present IKI Systems
 * Author: Daniel Zhang
 */

/// <reference types="vite/client" />
// Teaches tsc about `import.meta.env` and about importing a `.css` file for its side effect.
// Without it `tsc --noEmit` fails on both, and `npm run build` runs tsc before vite.
