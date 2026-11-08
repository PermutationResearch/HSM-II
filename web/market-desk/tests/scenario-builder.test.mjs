import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';import {tmpdir} from 'node:os';import {join} from 'node:path';import {createResearchJobs} from '../research-jobs.mjs';
import {validateScenario} from '../../research/core/scenario-builder.mjs';
const scenario={name:'Jobs report',event:'Unemployment',budget:50,branches:[{outcome:'Higher',instrument:'TLT',side:'short',allocation:40,leverage:1,take_pct:5,stop_pct:2},{outcome:'Lower',instrument:'SPY',side:'long',allocation:30,leverage:2,take_pct:4,stop_pct:3}]};
const result=validateScenario(scenario);assert.equal(result.branches[0].hypothetical_gain,2);assert.equal(result.branches[1].hypothetical_loss,-1.8);assert.equal(result.budget,50);
assert.throws(()=>validateScenario({...scenario,branches:[{...scenario.branches[0],allocation:51},scenario.branches[1]]}),/budget/i);
assert.throws(()=>validateScenario({...scenario,branches:[{...scenario.branches[0],leverage:0},scenario.branches[1]]}),/leverage/i);
assert.throws(()=>validateScenario({...scenario,branches:[scenario.branches[0]]}),/branches/i);
const dir=mkdtempSync(join(tmpdir(),'scenario-'));let jobs;try{jobs=createResearchJobs({dbPath:join(dir,'catalog.sqlite'),storePath:join(dir,'unused')});const saved=jobs.saveScenario(scenario);const updated=jobs.saveScenario({...scenario,id:saved.id,name:'Updated jobs'});assert.equal(updated.id,saved.id);assert.equal(jobs.listScenarios().length,1,'editing does not create another scenario');await jobs.close();jobs=createResearchJobs({dbPath:join(dir,'catalog.sqlite'),storePath:join(dir,'unused')});assert.deepEqual(jobs.listScenarios()[0],updated,'edited scenario survives restart');}finally{if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true});}
console.log('scenario builder: bounded branches and explicit hypothetical payoff passed');
