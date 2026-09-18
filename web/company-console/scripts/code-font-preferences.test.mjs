import assert from "node:assert/strict";
import test from "node:test";
import { readFile } from "node:fs/promises";

import {
  DEFAULT_CODE_FONT_PREFERENCES,
  parseCodeFontPreferences,
} from "../app/lib/code-font-preferences.ts";

const preferencesPath = new URL("../app/lib/code-font-preferences.ts", import.meta.url);
const settingsPath = new URL("../app/workspace/settings/page.tsx", import.meta.url);
const sourcePreviewPath = new URL("../app/components/workspace/WorkspaceFilesPanel.tsx", import.meta.url);
const diffPreviewPath = new URL("../app/components/workspace/WorkspaceDiffReviewPanel.tsx", import.meta.url);

test("keeps terminal, source, and diff font preferences separate and CSS-safe", () => {
  const parsed = parseCodeFontPreferences({ terminal: "Menlo", source: "Iosevka", diff: "Monaco" });
  assert.deepEqual(parsed, { terminal: "Menlo", source: "Iosevka", diff: "Monaco" });
  assert.equal(parseCodeFontPreferences({ source: "serif; color:red" }).source, DEFAULT_CODE_FONT_PREFERENCES.source);
  assert.equal(parseCodeFontPreferences(null).terminal, DEFAULT_CODE_FONT_PREFERENCES.terminal);
});

test("exposes independent local controls and applies source and diff surface tokens", async () => {
  const [preferences, settings, sourcePreview, diffPreview] = await Promise.all([
    readFile(preferencesPath, "utf8"),
    readFile(settingsPath, "utf8"),
    readFile(sourcePreviewPath, "utf8"),
    readFile(diffPreviewPath, "utf8"),
  ]);
  assert.match(preferences, /CODE_FONT_STORAGE_KEY/);
  assert.match(preferences, /hsm-font-\$\{surface\}/);
  assert.match(preferences, /\["terminal", "source", "diff"\]/);
  assert.match(settings, /CodeFontPreferencesPanel/);
  assert.match(sourcePreview, /var\(--hsm-font-source\)/);
  assert.match(diffPreview, /var\(--hsm-font-diff\)/);
});
