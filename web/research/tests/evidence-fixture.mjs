import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createEvidenceStore } from '../core/evidence-store.mjs';

const home = mkdtempSync(join(tmpdir(), 'research-fixture-'));
const store = createEvidenceStore({ home });
process.on('exit', () => { store.close(); rmSync(home, { recursive: true, force: true }); });

export const withEvidence = run => options => run({ evidenceStore: store, ...options });
