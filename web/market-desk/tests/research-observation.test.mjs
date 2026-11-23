import assert from 'node:assert/strict';
import {mkdtempSync,rmSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {researchTools} from '../research-mcp.mjs';
import {handleMcpMessage} from '../agent-mcp.mjs';

const dir=mkdtempSync(join(tmpdir(),'observation-')),path=join(dir,'ledger.json'),at=1577836800,iso=t=>new Date(t*1000).toISOString();
const decision={symbol:'NVDA',decision_at:iso(at),factors:{manager_count:{value:1,available_at:iso(at),source:'observed SEC filings',eligible_managers:1,excluded_managers:1,filings:[{accession:'a',url:'https://www.sec.gov/Archives/filing',observed_at:iso(at-1)},{accession:'b',url:'https://www.sec.gov/Archives/late',observed_at:iso(at+1)}]},late:{value:99,available_at:iso(at+1),source:'later'}},outcome:{return_pct:5,benchmark_return_pct:2,horizon_end:iso(at+100),observed_at:iso(at+110),benchmark_observed_at:iso(at+120)}};
decision.factors.verified={value:1,available_at:iso(at),source:'observed SEC filings',filings:[{accession:'a',url:'https://www.sec.gov/Archives/filing',observed_at:iso(at-1)}]};
decision.factors.missing_filing_details={value:1,available_at:iso(at),source:'observed SEC 13F manager snapshots'};
try {
 writeFileSync(path,JSON.stringify({decisions:[decision]}));
 const tools=researchTools({}, {thelma:path});
 const call=async(args)=>handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'inspect_research_observation',arguments:args}},{tools});
 const list=async(args)=>handleMcpMessage({jsonrpc:'2.0',id:3,method:'tools/call',params:{name:'list_research_observations',arguments:args}},{tools});
 const args={product:'thelma',entity:'NVDA',at,evaluated_at:at+115},early=(await call(args)).result.structuredContent;
 const listed=(await list({product:'thelma',evaluated_at:at+115})).result.structuredContent;assert.equal(listed.total,1);assert.equal(listed.rows[0].at,at);assert.deepEqual(listed.rows[0].available_features,['verified']);assert.equal(listed.rows[0].outcome_status,'unavailable');assert.equal('facts' in listed.rows[0],false,'listing does not expose fact values');
 assert.equal(early.facts.manager_count.status,'invalid_provenance');assert.equal(early.facts.manager_count.value,null);assert.equal(early.facts.manager_count.filings.length,1);assert.equal(early.facts.manager_count.filings[0].accession,'a');assert.equal(early.facts.manager_count.excluded_filing_references,1);
 assert.equal(early.facts.verified.value,1);assert.equal(early.facts.verified.filings[0].url,'https://www.sec.gov/Archives/filing');
 assert.equal(early.facts.missing_filing_details.status,'invalid_provenance');assert.equal(early.facts.missing_filing_details.value,null);
 assert.equal(early.facts.late.status,'late');assert.equal(early.facts.late.value,null);assert.equal(early.outcome.status,'unavailable');
 const later=(await call({...args,evaluated_at:at+121})).result.structuredContent;assert.equal(later.outcome.value,3);assert.equal(later.outcome.unit,'percentage_points');
 const check=await handleMcpMessage({jsonrpc:'2.0',id:2,method:'tools/call',params:{name:'research_workspace',arguments:{product:'thelma',action:'check',request_json:JSON.stringify({features:[{id:'manager_count'}],evaluated_at:at+121})}}},{tools});assert.equal(check.result.structuredContent.coverage.features.manager_count.missing,1,'contradictory filing provenance cannot enter research scoring');
 writeFileSync(path,JSON.stringify({decisions:[decision,decision]}));assert.equal((await call(args)).result.isError,true,'ambiguous observations are refused');
 const duplicate=(await list({product:'thelma',evaluated_at:at+115,limit:1,offset:1})).result.structuredContent;assert.equal(duplicate.total,2);assert.equal(duplicate.rows[0].ambiguous,true,'duplicates remain identifiable across pages');
 writeFileSync(path,JSON.stringify({decisions:[decision,{symbol:'OLD',as_of:'2020-01-01'}, {...decision,symbol:'LATER',decision_at:iso(at+200)}]}));const bounded=(await list({product:'thelma',evaluated_at:at+115})).result.structuredContent;assert.equal(bounded.total,1,'future observations do not appear');assert.equal(bounded.excluded_untimestamped,1);
 console.log('Observation evidence: point-in-time facts, filing provenance and maturity passed');
} finally {rmSync(dir,{recursive:true,force:true});}
