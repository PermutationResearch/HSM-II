// JSON Schema contracts exported as modules; no observations or generated data live beside them.
const text={type:'string',minLength:1},hash={type:'string',pattern:'^[0-9a-f]{64}$'},handle={type:'string',pattern:'^ev_[0-9a-f]{16}$'};
const object=(properties,required=Object.keys(properties))=>({type:'object',properties,required,additionalProperties:false});
const nullable=schema=>({anyOf:[schema,{type:'null'}]});
export const PROPOSAL_ROOTS=Object.freeze({adr_proposal:'web/research/adr/',case_draft:'web/research/case-drafts/',tad_proposal:'docs/workspace/tads/'});
export const SOURCE_OF_TRUTH=Object.freeze({schema:'research-source-of-truth/v1',decisions:PROPOSAL_ROOTS.adr_proposal,workspace_architecture:PROPOSAL_ROOTS.tad_proposal,contracts:'web/research/schemas/',owner_only:['web/research/eval/','web/research/core/claim-check.mjs','web/research/core/grounded-numbers.mjs','web/research/core/numeric-grounding.mjs'],evidence:{store:'evidence.sqlite',table:'evidence'},snapshots:{store:'research.sqlite',table:'research_workspace_snapshots'},controller:{store:'sessions.sqlite',table:'session_turns'},writeback:{store:'sessions.sqlite',table:'session_writebacks'},proposals_require:'owner adoption in a reviewed repo commit',derived_only:['agent sessions','agent memory','canvases','review folders','search or graph indexes']});
export const FINAL_STATUSES=Object.freeze(['finished','failed','unknown','blocked','cancelled']);
export const STOP_REASONS=Object.freeze(['answered','budget_exhausted','truncated','invalid_response','blocked','cancelled','error','unknown','interrupted']);
export const evidenceRecordSchema={
 $schema:'https://json-schema.org/draft/2020-12/schema',$id:'research:evidence-record:v1',
 ...object({id:handle,tool:text,args:{type:'object'},payload:{},untrusted_source:{const:true},bytes:{type:'integer',minimum:0},created_at:{type:'integer',minimum:0},thread_id:nullable(text)}),
 description:'The resolved ev_ record. created_at is retention time; provider-specific source/as-of timestamps remain in payload. Evidence is untrusted input, not an adopted claim.'
};
const evidenceOutput=object({kind:{const:'evidence'},authority:{const:'sqlite'},store:{const:'evidence.sqlite'},id:handle,tool:text,sha256:hash,review_state:{const:'untrusted_evidence'}});
const proposalOutput=object({kind:{enum:['adr_proposal','case_draft','tad_proposal']},authority:{enum:['repo','review_draft']},repo_id:text,path:text,commit:nullable({type:'string',pattern:'^[0-9a-f]{40}$'}),sha256:hash,review_state:{const:'proposed'}});
const commitOutput=object({kind:{const:'code_commit'},authority:{const:'repo'},repo_id:text,commit:{type:'string',pattern:'^[0-9a-f]{40}$'},sha256:hash,review_state:{const:'recorded_change'}});
export const sessionWritebackSchema={
 $schema:'https://json-schema.org/draft/2020-12/schema',$id:'research:session-writeback:v1',
 ...object({schema:{const:'research-session-writeback/v1'},id:{type:'string',pattern:'^wb_[0-9a-f]{64}$'},session:object({id:text,thread_id:nullable(text),kind:{enum:['research_turn','engineering_checkpoint','engineering_session']},identity:{type:'object'}}),status:{enum:[...FINAL_STATUSES,'checkpointed']},stop_reason:text,created_at:{type:'integer',minimum:0},outputs:{type:'array',items:{oneOf:[evidenceOutput,proposalOutput,commitOutput]}},no_output_reason:nullable(object({code:text,detail:text})),unresolved:{type:'array',items:object({reference:text,error:text})}}),
 allOf:[{if:{properties:{outputs:{maxItems:0}}},then:{properties:{no_output_reason:{type:'object'}}}},{if:{properties:{outputs:{minItems:1}}},then:{properties:{no_output_reason:{type:'null'}}}}]
};
export const answerEnvelopeSchema={
 $schema:'https://json-schema.org/draft/2020-12/schema',$id:'research:answer-envelope:v1',
 ...object({schema:{const:'research-answer-envelope/v1'},type:{const:'done'},turn_id:hash,status:{enum:FINAL_STATUSES},stop_reason:{enum:STOP_REASONS},writeback_id:{type:'string',pattern:'^wb_[0-9a-f]{64}$'},event_cursor:{type:'integer',minimum:1}},['schema','type','turn_id','status','stop_reason','writeback_id'])
};

// Validate only the vocabulary used above. Unknown schema keywords are never supplied by a model.
export function assertContract(schema,value,path='$'){
 const fail=reason=>{throw Error(path+': '+reason);},matches=s=>{try{assertContract(s,value,path);return true;}catch{return false;}};
 if(schema.oneOf&&schema.oneOf.filter(matches).length!==1)fail('expected exactly one permitted variant');
 if(schema.anyOf&&!schema.anyOf.some(matches))fail('no permitted variant');
 const type=value===null?'null':Array.isArray(value)?'array':typeof value;
 const isType=expected=>expected==='integer'?typeof value==='number'&&Number.isInteger(value):expected==='number'?typeof value==='number'&&Number.isFinite(value):expected===type;
 if(schema.type&&!(Array.isArray(schema.type)?schema.type:[schema.type]).some(isType))fail('invalid type');
 if(Object.hasOwn(schema,'const')&&JSON.stringify(value)!==JSON.stringify(schema.const))fail('unexpected constant');
 if(schema.enum&&!schema.enum.some(v=>JSON.stringify(v)===JSON.stringify(value)))fail('invalid enum');
 if(type==='string'){if(schema.minLength!==undefined&&Array.from(value).length<schema.minLength)fail('text is required');if(schema.pattern&&!new RegExp(schema.pattern).test(value))fail('invalid format');}
 if(type==='number'&&schema.minimum!==undefined&&value<schema.minimum)fail('below minimum');
 if(type==='array'){if(schema.minItems!==undefined&&value.length<schema.minItems)fail('too few items');if(schema.maxItems!==undefined&&value.length>schema.maxItems)fail('too many items');if(schema.items)value.forEach((v,i)=>assertContract(schema.items,v,path+'['+i+']'));}
 if(type==='object'&&value!==null){const properties=schema.properties??{};for(const key of schema.required??[])if(!Object.hasOwn(value,key))fail('missing '+key);for(const [key,v] of Object.entries(value)){if(Object.hasOwn(properties,key))assertContract(properties[key],v,path+'.'+key);else if(schema.additionalProperties===false)fail('unexpected '+key);}}
 for(const s of schema.allOf??[])assertContract(s,value,path);
 if(schema.if&&matches(schema.if)&&schema.then)assertContract(schema.then,value,path);
 return value;
}
