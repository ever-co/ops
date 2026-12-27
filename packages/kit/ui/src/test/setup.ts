// SPDX-License-Identifier: Apache-2.0
// DOM test setup: unmount after every test (vitest runs without globals, so testing-library cannot
// register its own cleanup), and make happy-dom report `animation-name: none` like a browser does —
// Kobalte's presence otherwise waits for an animation that never ends and keeps closed overlays mounted.
import { cleanup } from "@solidjs/testing-library";
import { afterEach } from "vitest";

document.head.insertAdjacentHTML(
  "beforeend",
  "<style>*, ::before, ::after { animation-name: none; }</style>",
);
afterEach(() => cleanup());
