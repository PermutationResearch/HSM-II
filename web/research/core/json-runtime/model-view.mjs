import {shapeForModel,SHAPE_BUDGET,seriesHeavy} from './output-shape.mjs';
import {compactTable} from './compact-table.mjs';
export function redactSecrets(v,secrets=[]) {return typeof v==='string'?secrets.reduce((s,x)=>x.length>=8?s.replaceAll(x,'[REDACTED]'):s,v):Array.isArray(v)?v.map(x=>redactSecrets(x,secrets)):v&&typeof v==='object'?Object.fromEntries(Object.entries(v).map(([k,x])=>[redactSecrets(k,secrets),redactSecrets(x,secrets)])):v;}
export function modelToolView({payload,content,tool,evidenceId,budget=SHAPE_BUDGET,compact=false,secrets=[]}) {
 if(!Number.isInteger(budget)||budget<512||budget>24000)throw new Error('max_output_bytes must be between 512 and 24000');
 let view;try{view=JSON.parse(content)}catch{view={message:String(content)}}
 if(!view||typeof view!=='object'||Array.isArray(view))view={value:view};
 evidenceId=evidenceId??view.evidence_id;
 view={...view,untrusted_source:true,...(evidenceId?{evidence_id:evidenceId}:{})};
 if(compact&&Array.isArray(payload?.rows)&&payload.rows.length){const table=compactTable(redactSecrets(payload.rows.slice(0,5),secrets));if(table){view.rows_compact=table;view.row_count=payload.rows.length;if(payload.rows.length>5)view.model_context_truncated=true;if(evidenceId)view.retrieval='Use zoom_evidence with the evidence_id and path to retrieve retained data.';delete view.rows;}}
 view=redactSecrets(view,secrets);
 if(view.rows_compact&&Buffer.byteLength(JSON.stringify(view),'utf8')>budget){delete view.rows_compact;view.model_context_truncated=true;}
 if(Buffer.byteLength(JSON.stringify(view),'utf8')>budget||seriesHeavy(view))view=shapeForModel(view,{tool,evidenceId,budget});
 view.untrusted_source=true;
 if(evidenceId&&!String(evidenceId).startsWith('ev_')&&view.model_context_truncated)view.retrieval='Use inspect_turn_evidence with this evidence_id during this turn.';
 if(Buffer.byteLength(JSON.stringify(view),'utf8')>budget){view=shapeForModel({untrusted_source:true},{tool,evidenceId,budget});view.untrusted_source=true;}
 return JSON.stringify(view);
}
export function environmentSecrets(env=process.env){return Object.entries(env).filter(([k,v])=>/(?:API_?KEY|SECRET|PASSWORD|TOKEN|PRIVATE_KEY|CREDENTIAL|AUTHORIZATION)/i.test(k)&&typeof v==='string'&&v.length>=8).map(([,v])=>v);}
