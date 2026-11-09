// Light surfaces stay readable (2026-11-08, owner: "in light mode the text in the box isn't even readable"). Every
// renderer-catalog example and the visual gallery, drawn in the app's light mode, under the Light visual theme and
// with both: no text below 3:1 against the background it sits on. The audit lists where a failure sits.
import test from 'node:test';
import assert from 'node:assert/strict';
import { chromium, launchOptions } from './playwright-env.mjs';
import { MIN_CONTRAST, auditLightContrast } from '../scripts/research/light-contrast-audit.mjs';

test(`every renderer reads at ${MIN_CONTRAST}:1 or better on light surfaces`, { timeout: 240_000 }, async () => {
  for (const { mode, failures } of await auditLightContrast({ chromium, launchOptions })) {
    assert.deepEqual(failures.map(f => `${f.ratio} ${f.where} "${f.text}" (${f.kind})`), [], `${mode}: text under ${MIN_CONTRAST}:1`);
  }
});
