import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { loadDataset } from '../research/common-data.mjs';

const dir=mkdtempSync(join(tmpdir(),'thelma-outcome-'));
try {
  const ledger=join(dir,'ledger.json'), sidecar=join(dir,'outcomes.json');
  const decision={decision_id:'p:1',symbol:'NVDA',decision_at:'2026-01-01T10:00:00Z',factors:{}};
  const outcome={return_pct:2,benchmark_return_pct:1,horizon_end:'2026-02-01T00:00:00Z',observed_at:'2026-02-02T00:00:00Z',benchmark_observed_at:'2026-02-02T00:00:00Z'};
  writeFileSync(ledger,JSON.stringify({decisions:[decision]}));
  writeFileSync(sidecar,JSON.stringify({generated_by:'market-desk-thelma-outcomes/v1',decisions:[{...decision,outcome}]}));
  const load=()=>loadDataset('thelma',{}, {thelma:ledger,thelmaOutcomes:sidecar});
  assert.equal(load().rows[0].outcome.value,1,'matching decision receives the measured sidecar outcome');
  writeFileSync(ledger,JSON.stringify({decisions:[decision,decision]}));
  assert.ok(load().rows.every(row=>row.outcome.value===null),'ambiguous duplicate ledger identities do not receive the outcome');
  writeFileSync(ledger,JSON.stringify({decisions:[decision]}));
  writeFileSync(sidecar,JSON.stringify({generated_by:'market-desk-thelma-outcomes/v1',decisions:[{...decision,symbol:'TSLA',outcome}]}));
  assert.equal(load().rows[0].outcome.value,null,'a different instrument cannot attach to the decision');
} finally {rmSync(dir,{recursive:true,force:true});}
