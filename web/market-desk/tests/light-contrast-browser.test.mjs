// Light surfaces stay readable (2026-11-08, owner: "in light mode the text in the box isn't even readable", then the
// gallery buttons, Tools, New chat and the sidebar toggle). Every renderer-catalog example, the visual gallery and the
// app's chrome (hovered too), in the app's light mode, under the Light visual theme, with both, and the light app under
// two dark visual themes: no text below 3:1 against what it sits on, and no app control text below 4.5:1. The audit lists where a failure sits; its
// --all-themes run covers the light app under every visual theme.
import test from 'node:test';
import assert from 'node:assert/strict';
import { chromium, launchOptions } from './playwright-env.mjs';
import { MIN_CONTRAST, MODES, auditLightContrast } from '../scripts/research/light-contrast-audit.mjs';

const modes = [...MODES, ...['midnight', 'pastel'].map(visual => ({ name: `light app · ${visual} visuals`, theme: 'light', visual }))];

test(`every renderer reads at ${MIN_CONTRAST}:1 or better on light surfaces`, { timeout: 300_000 }, async () => {
  for (const { mode, failures } of await auditLightContrast({ chromium, launchOptions, modes })) {
    assert.deepEqual(failures.map(f => `${f.ratio} ${f.where} "${f.text}" (${f.kind})`), [], `${mode}: text under ${MIN_CONTRAST}:1`);
  }
});
