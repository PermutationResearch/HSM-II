import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

test("workspace shell keeps navigation accessible and reserves the rail for selected work", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");

  assert.match(shell, /aria-expanded=\{moreNavOpen\}/);
  assert.match(shell, /aria-controls="workspace-tools-nav"/);
  assert.match(shell, /id="workspace-tools-nav"/);
  assert.doesNotMatch(shell, /pc-orientation-strip/);
  assert.match(shell, /const hasRailContext = Boolean\(propertiesSelection\)/);
  assert.doesNotMatch(shell, /const hasRailContext = onStart/);
  assert.match(shell, /<RuntimeControl \/>/);
});

test("run story uses a bounded live region and keyboard-native selection", () => {
  const timeline = read("app/components/console/VerifiedRunTimeline.tsx");
  const actions = read("app/components/console/RunStoryActionBar.tsx");
  const nodes = read("app/components/console/RunStoryNodeTree.tsx");

  assert.match(timeline, /aria-busy=\{storyQuery\.isFetching\}/);
  assert.doesNotMatch(timeline, /role="status"/);
  assert.match(actions, /role="status"/);
  assert.match(actions, /aria-live="polite"/);
  assert.match(actions, /aria-atomic="true"/);
  assert.match(nodes, /aria-current=\{selected \? "step"/);
  assert.match(nodes, /focus-visible:outline/);
});

test("minimal workspace CSS includes focus and reduced-motion support for calm usability", () => {
  const css = read("app/globals.css");

  assert.match(css, /focus-visible/);
  assert.match(css, /prefers-reduced-motion: reduce/);
});

test("workspace shell follows the Marina-led control-plane visual contract", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");
  const css = read("app/globals.css");

  assert.match(shell, /data-cf-os-shell/);
  assert.match(shell, /data-cf-os-sidebar/);
  assert.match(shell, /data-cf-os-topbar/);
  assert.match(shell, /data-cf-os-canvas/);
  assert.match(shell, /data-cf-os-right-rail/);
  assert.match(shell, /HSM Company OS/);
  // Two-accent system: mint is the primary/interaction color, amber is money/rank.
  assert.match(css, /--primary:\s*var\(--accent-mint\)/);
  assert.match(css, /--accent-amber:/);
  assert.match(css, /--rank-top:\s*var\(--accent-amber\)/);
  // The shell follows the OS dark preference instead of forcing a light palette,
  // and the retired Cloudflare brand orange stays out of the token set.
  assert.match(css, /@media \(prefers-color-scheme: dark\)\s*\{\s*:root\s*\{\s*color-scheme: dark;/);
  assert.doesNotMatch(css, /#ff4801/i);
  assert.match(css, /--apple-sidebar:\s*var\(--surface\)/);
  assert.match(css, /\.cf-os-shell \.nd-ws-nav-link--active \.nd-ws-nav-icon/);
  assert.match(css, /Legacy dark cockpit compatibility/);
  assert.match(css, /bg-\[#0d1117\]/);
  assert.match(css, /border-\[#30363D\]/);
});

test("shared workspace route state uses a compact progressive-disclosure strip", () => {
  const pattern = read("app/components/workspace/WorkspacePagePattern.tsx");
  const css = read("app/globals.css");

  assert.match(pattern, /aria-label="Primary action"/);
  assert.match(pattern, /pc-page-pattern__disclosures/);
  assert.equal((pattern.match(/<details className="pc-page-pattern__section">/g) || []).length, 3);
  assert.match(pattern, /requirements\.length} ready/);
  assert.match(pattern, /evidence\.length} available/);
  assert.match(css, /\.pc-page-pattern__section summary::after/);
  assert.doesNotMatch(pattern, /One obvious next action/);
});

test("Start composer uses semantic surfaces and intent-only primary action", () => {
  const start = read("app/components/workspace/FirstRunOnboarding.tsx");

  assert.match(start, /data-testid="start-command-composer"/);
  assert.match(start, /data-testid="start-subagents"/);
  assert.match(start, /bg-primary/);
  assert.doesNotMatch(
    start.slice(start.indexOf('data-testid="start-command-composer"'), start.indexOf('data-testid="start-subagents"')),
    /bg-black\/30|border-\[#2c333d\]|bg-emerald-500/,
  );
});
