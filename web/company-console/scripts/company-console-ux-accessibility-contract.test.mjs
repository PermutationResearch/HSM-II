import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

test("workspace shell explains the minimalist operating loop and exposes accessible nav state", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");

  assert.match(shell, /aria-expanded=\{moreNavOpen\}/);
  assert.match(shell, /aria-controls="workspace-tools-nav"/);
  assert.match(shell, /id="workspace-tools-nav"/);
  assert.match(shell, /Start with the smallest clear next step/);
  assert.match(shell, /Document the proof/);
  assert.match(shell, /Ask for approval before mutation/);
});

test("verified run timeline icons are decorative and status regions are announced", () => {
  const timeline = read("app/components/console/VerifiedRunTimeline.tsx");

  assert.match(timeline, /aria-busy=\{runQuery\.isFetching\}/);
  assert.match(timeline, /role="status"/);
  assert.match(timeline, /aria-label="Verified run evidence completeness"/);
  assert.match(timeline, /aria-hidden/);
  assert.match(timeline, /Evidence complete/);
  assert.match(timeline, /Needs attention/);
});

test("minimal workspace CSS includes focus and reduced-motion support for calm usability", () => {
  const css = read("app/globals.css");

  assert.match(css, /\.pc-orientation-strip/);
  assert.match(css, /\.pc-orientation-step/);
  assert.match(css, /focus-visible/);
  assert.match(css, /prefers-reduced-motion: reduce/);
});
