const fs=require('node:fs'),{spawnSync}=require('node:child_process'),assert=require('node:assert/strict');
const bundle=fs.readFileSync('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout/integrations/company-os-openui/dist/server-compiler.js','utf8');
const request={operation:'publish',companyId:'10000000-0000-4000-8000-000000000001',source:'root = Stack([Text("ordered keys")]);',state:{},title:'Synthetic publication',runId:'30000000-0000-4000-8000-000000000003',idempotencyKey:'publish-once'};
function invoke(input){const r=spawnSync('/usr/local/bin/node',['-'],{input:`${bundle}\nmodule.exports.dispatch(${JSON.stringify(input)}).then(v=>process.stdout.write(JSON.stringify(v)));`,env:{},encoding:'utf8',timeout:10000,maxBuffer:512*1024});assert.equal(r.status,0,r.stderr);return JSON.parse(r.stdout);}
function sort(v){if(Array.isArray(v))return v.map(sort);if(v&&typeof v==='object')return Object.fromEntries(Object.keys(v).sort().map(k=>[k,sort(v[k])]));return v;}
const first=invoke({request});assert.equal(first.call.method,'POST');
const result={id:'30000000-0000-4000-8000-000000000003',companyId:request.companyId,owner:'agent',revision:1,lifecycle:'active',provenance:{kind:'agent',sourceId:request.runId},createdAt:'2026-10-13T00:00:00Z',updatedAt:'2026-10-13T00:00:00Z',content:first.call.body.content};
const original=invoke({request,responses:[{call:first.call,result}]});assert.ok(original.result,JSON.stringify(original));
const sorted=invoke({request,responses:[{call:sort(first.call),result}]});assert.equal(sorted.error,'Compiler backend transcript mismatch');
const receipt={schema:'hsm.openui_reordered_public_transcript_regression.v1',status:'old_bundle_failure_proven',original_property_order:'accepted',same_JSON_values_recursively_sorted_object_keys:'refused',error:sorted.error,authority_widened:false,provider_or_database_calls:false};
fs.writeFileSync('/private/tmp/zeron-candidate-api-acceptance-01a13466/openui-reordered-transcript-red.json',JSON.stringify(receipt,null,2)+'\n');process.stdout.write(JSON.stringify(receipt)+'\n');
