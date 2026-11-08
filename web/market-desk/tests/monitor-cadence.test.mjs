import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createResearchJobs } from '../research-jobs.mjs';

const dir=mkdtempSync(join(tmpdir(),'monitor-cadence-')),original=Date.now;
const jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused.sqlite')});
try {
  Date.now=()=>100_000_000;
  jobs.recordMonitor('thelma_collector','no_due_decisions',null,null,100_000-3600);
  jobs.recordMonitor('trenches','ok',null,null,100_000-3600);
  let rows=jobs.monitorStatus();
  assert.equal(rows.find(r=>r.product==='thelma_collector').stale,false,'daily collector is not stale after an hour');
  assert.equal(rows.find(r=>r.product==='trenches').stale,true,'five-minute monitor remains stale after an hour');
  Date.now=()=>1000*(100_000+86400);
  rows=jobs.monitorStatus();
  assert.equal(rows.find(r=>r.product==='thelma_collector').stale,true,'missed daily check becomes stale');
} finally {Date.now=original;await jobs.close();rmSync(dir,{recursive:true,force:true});}
