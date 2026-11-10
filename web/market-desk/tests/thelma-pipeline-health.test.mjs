import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { readThelmaPipelineHealth } from '../research/thelma-pipeline-health.mjs';
import { monitorOnce } from '../research/workspace-monitor.mjs';

const dir=mkdtempSync(join(tmpdir(),'thelma-pipeline-health-'));
try {
  assert.equal(readThelmaPipelineHealth(dir).status,'no_runs');
  writeFileSync(join(dir,'pipeline-premarket-20261105T130000Z.log'),'=== Thelma Finance pipeline done at 2026-11-05T13:00:00Z ===\n');
  assert.equal(readThelmaPipelineHealth(dir).status,'ok');
  writeFileSync(join(dir,'pipeline-postmarket-20261106T221308Z.log'),"Traceback (most recent call last):\nModuleNotFoundError: No module named 'yaml'\nsecret=do-not-expose\n");
  const failed=readThelmaPipelineHealth(dir);
  assert.equal(failed.status,'failed');
  assert.equal(failed.failure,'missing_python_dependency');
  assert.equal(failed.missing_module,'yaml');
  assert.equal(JSON.stringify(failed).includes('do-not-expose'),false);
  const records=[];
  monitorOnce({recordMonitor:(...args)=>records.push(args)}, {thelmaPipelineLogs:dir}, 123);
  assert.equal(records.find(([product])=>product==='thelma_pipeline')[1],'failed');
  writeFileSync(join(dir,'pipeline-postmarket-20261106T230000Z.log'),"Traceback (most recent call last):\nModuleNotFoundError: No module named 'secret/invalid'\n");
  const invalid=readThelmaPipelineHealth(dir);assert.equal(invalid.failure,'missing_python_dependency');assert.equal(invalid.missing_module,undefined);assert.equal(JSON.stringify(invalid).includes('secret'),false);
  writeFileSync(join(dir,'pipeline-weekly-20261107T120000Z.log'),'=== Thelma Finance pipeline start ===\n');
  assert.equal(readThelmaPipelineHealth(dir).status,'incomplete');
  assert.equal(readThelmaPipelineHealth(join(dir,'missing')).status,'unavailable');
  console.log('THELMA pipeline health: latest completed, failed and incomplete runs distinguished');
} finally {rmSync(dir,{recursive:true,force:true});}
