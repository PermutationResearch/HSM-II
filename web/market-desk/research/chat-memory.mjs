// The Company OS implementation shares the OptChat summary-tree design.
import {mkdirSync,readdirSync,chmodSync,existsSync} from 'node:fs';
import {DatabaseSync} from 'node:sqlite';
import {join} from 'node:path';
import {Memory} from '../../research/memory/memory.mjs';
import {comparisonSpecStream} from '../../research/core/json-runtime/comparison-specstream.mjs';
import {visualSpecStream,validateVisual} from '../../research/core/json-runtime/visual-catalog.mjs';
import {polymarketRuleVisual} from '../../research/core/polymarket-rule-visual.mjs';
import {runEvents} from '../../research/core/venue-compare.mjs';
import {presentationHints} from '../../research/core/presentation-hints.mjs';
import {hasNumericClaim} from '../../research/core/numeric-grounding.mjs';
import {restoredAnswerIsGrounded} from './restore-answer-evidence.mjs';
import {restoredVisualIsGrounded} from './restore-visual-evidence.mjs';

export function createChatMemory({home,modelCall,reopenRun,evidenceStore=null}){
 const sessions=new Map(),controller=new AbortController();
 function open(id){
  if(!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(id))throw Error('Invalid conversation ID');
  if(sessions.has(id))return sessions.get(id);
  const dir=join(home,'research-chats');mkdirSync(dir,{recursive:true,mode:0o700});
  const summarize=async({systemPrompt,messages})=>{
   const content=messages.map(m=>({role:m.role,content:(m.content||[]).filter(x=>x.type==='text').map(x=>x.text).join('\n')}));
   const reply=await modelCall({messages:[{role:'system',content:systemPrompt},...content],tools:[]},{signal:controller.signal});
   if(!reply.content?.trim())throw Error('Memory compressor returned no text');
   return {role:'assistant',content:[{type:'text',text:reply.content}]};
  };
  const path=join(dir,`${id}.sqlite`);const memory=Memory.open(path,{summarize,limits:{attempts:2,retryMs:1000}});chmodSync(path,0o600);sessions.set(id,memory);return memory;
 }
 function list({activeIds=new Set()}={}){
  const dir=join(home,'research-chats'),threads=[],errors=[];let files;try{files=readdirSync(dir)}catch(e){if(e.code==='ENOENT')return {threads,errors};throw e}
  for(const file of files){if(!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\.sqlite$/i.test(file))continue;let db;
   try{db=new DatabaseSync(join(dir,file),{readOnly:true});const rows=db.prepare('SELECT i,kind,text FROM messages ORDER BY i').all(),turns=[];let turn;
    for(const row of rows){if(row.kind==='user'){turn={question:row.text,events:[]};turns.push(turn)}else if(turn&&row.kind==='talk'){if(turn.evidenceRejected)continue;const ids=row.text.match(/\bev_[0-9a-f]{16}\b/g)||[];let missing=false;if(evidenceStore)for(const id of ids)try{evidenceStore.get(id)}catch{missing=true;break}const legacy=Boolean(evidenceStore&&!ids.length&&(/\p{Nd}/u.test(row.text)||hasNumericClaim(row.text)));if(evidenceStore&&ids.length&&!missing&&!restoredAnswerIsGrounded(row.text,turn.question,evidenceStore))missing=true;turn.events.push(missing?{type:'error',text:'The answer cannot be shown because its recorded evidence is unavailable.'}:legacy?{type:'error',text:'Legacy numeric answer withheld: its evidence link was not recorded. The original remains in conversation recovery.'}:{type:'answer',text:row.text});}else if(turn&&row.kind==='tool'){if(turn.evidenceRejected)continue;const value=JSON.parse(row.text),p=value.payload;if(!p||p.error)continue;if(evidenceStore&&!value.evidence_id){turn.events.push({type:'error',text:'Legacy result withheld: its evidence link was not recorded. The original remains in conversation recovery.'});continue}if(value.evidence_id&&evidenceStore){try{const recorded=evidenceStore.get(value.evidence_id);if(recorded.tool!==value.name||JSON.stringify(recorded.payload)!==JSON.stringify(p)||!restoredVisualIsGrounded(value.name,recorded,turn.question,evidenceStore))throw Error('Evidence mismatch')}catch{turn.evidenceRejected=true;turn.events=turn.events.filter(event=>event.type==='error');turn.events.push({type:'error',text:'Recorded evidence is unavailable or does not match the journal.'});continue}}if(p.kind==='research_run'){try{turn.events.push(...(reopenRun?reopenRun(p.run_id).events:runEvents(p)));}catch{turn.events.push({type:'run_receipt',data:{run_id:p.run_id,committed:p.committed===true,verification_error:'Saved evidence could not be verified.'}});}continue;}let event={type:'evidence',name:value.name,data:p,...(value.name==='replay_crypto_threshold_portfolio'?{message_id:row.i}:{})};if(['replay_pinechart_maker','save_pinechart_maker_experiment','get_pinechart_maker_experiment','compare_pinechart_maker_experiments'].includes(value.name)){try{const visual=validateVisual(presentationHints('replay_pinechart_maker',['replay_pinechart_maker','compare_pinechart_maker_experiments'].includes(value.name)?p:p?.result)?.available?.[0]?.visual);if(visual){const snapshots=[...visualSpecStream(visual)];event={type:'ui_spec',stream_id:`restored-${turns.length}-${turn.events.length}`,spec:snapshots.at(-1)};}}catch{/* Preserve the recorded evidence if it cannot be rendered. */}}else if(value.name==='open_research_workspace')event={type:'mcp_app',resource_uri:'ui://research/workspace',arguments:value.args||{},data:p};else if(p.kind==='polymarket')event={type:'market',data:{...p,query:value.args?.query}};else if(p.kind==='asset_comparison')event={type:'asset_comparison',data:p};else if(p.kind==='backpack_book')event={type:'book',data:p};else if(p.kind==='tool_latency')event={type:'latency',data:p};else if(value.name==='get_macro_board')event={type:'macro',data:p};else if(value.name==='present_evidence_visual'||value.name==='review_polymarket_rules'){try{const visual=validateVisual(value.name==='present_evidence_visual'?p:polymarketRuleVisual(p));if(visual){const snapshots=[...visualSpecStream(visual)];event={type:'ui_spec',stream_id:`restored-${turns.length}-${turn.events.length}`,spec:snapshots.at(-1)};}}catch{/* Keep the original evidence if it cannot be rendered. */}}else if(value.name==='visualize_data')event={type:'visual_data',data:p};else if(value.name==='html_render')event={type:'html_render',data:p};else if(value.name==='create_pdf_report')event={type:'pdf_report',data:p};else if(value.name==='draft_scenario')event={type:'scenario',data:p.scenario};else if(value.name==='workspace_monitor_status')event={type:'monitor',data:p.products||[]};else if(['get_research_comparison','run_research_comparison'].includes(value.name)&&p.result?.alternatives){try{const snapshots=[...comparisonSpecStream(p)];event={type:'ui_spec',stream_id:`restored-${turns.length}-${turn.events.length}`,spec:snapshots.at(-1)};}catch{/* Preserve older or invalid comparisons as ordinary evidence. */}}event.name??=value.name;if(value.evidence_id)event.evidence_id=value.evidence_id;turn.events.push(event);if(value.name==='review_polymarket_rules'&&event.type==='ui_spec'&&Array.isArray(p.signals)){const signals=p.signals.filter(row=>typeof row.id==='string'&&row.id&&typeof row.name==='string').slice(0,50).map(({id,name})=>({id,name}));if(signals.length)turn.events.push({type:'evidence',name:'polymarket_rule_actions',data:{signals}});}}}
    const id=file.slice(0,-7);for(const [index,item] of turns.entries()){if(!item.events.some(e=>e.type==='answer')&&!(activeIds.has(id)&&index===turns.length-1))item.events.push({type:'error',text:'Research was interrupted before a final answer was saved.'})}if(turns.length)threads.push({id,title:turns[0].question.slice(0,48),turns});
   }catch{errors.push(file)}finally{db?.close()}
  }return {threads,errors};
 }
 function existing(id){
  if(typeof id!=='string'||!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(id))throw Error('Invalid conversation ID');
  if(!existsSync(join(home,'research-chats',`${id}.sqlite`)))throw Error('Conversation not found');
  return open(id);
 }
 function recover(id,{start=0,limit=10}={}){
  if(!Number.isSafeInteger(start)||start<0||!Number.isSafeInteger(limit)||limit<1||limit>50)throw Error('Start must be non-negative and limit must be between 1 and 50');
  const log=existing(id).log;
  const messages=log.slice(start,start+limit).map(({i,kind,text})=>{const characters=Array.from(text),truncated=characters.length>2000;return {id:i,kind,text:characters.slice(0,2000).join(''),truncated,next_offset:truncated?2000:null};});
  return {conversation_id:id,messages,next:start+messages.length<log.length?start+messages.length:null,notice:'Conversation context is not financial evidence. Reopen the underlying research records to verify financial claims.'};
 }
 function readMessage(id,{message_id,offset=0,limit=4000}={}){
  if(!Number.isSafeInteger(message_id)||message_id<0||!Number.isSafeInteger(offset)||offset<0||!Number.isSafeInteger(limit)||limit<1||limit>10000)throw Error('Message ID and offset must be non-negative; limit must be between 1 and 10000');
  const message=existing(id).log[message_id];
  if(!message)throw Error('Message not found');
  const characters=Array.from(message.text),text=characters.slice(offset,offset+limit).join(''),end=offset+Math.min(limit,Math.max(0,characters.length-offset));
  return {conversation_id:id,message_id,kind:message.kind,offset,text,next_offset:end<characters.length?end:null,notice:'Offsets count Unicode code points. Conversation context is not financial evidence. Oversized messages may already have been capped when stored.'};
 }
 function compact(id){
  const memory=existing(id);
  if(memory.pending())throw Error('Conversation summaries are still being prepared; try again shortly');
  const before=memory.viewBytes(),previous=memory.view.map(part=>({...part}));
  memory.reduce(memory.view,()=>memory.viewBytes(),memory.limits.view,before/2);
  if(memory.viewBytes()>=before)memory.view=previous;
  else {memory.viewTarget=undefined;memory.persistView();memory.compactView=memory.view.map(part=>({...part}));memory.compactTarget=memory.limits.compact/2;memory.fitCompact();}
  return {before_bytes:before,after_bytes:memory.viewBytes(),provider_compacted:false,note:'Research conversation context was reduced using completed summaries. Provider sessions and token counts are not available for this operation; retained messages remain available for recovery.'};
 }
 function savedPortfolio(id,messageId){if(!Number.isSafeInteger(messageId)||messageId<0)throw Error('Invalid saved replay reference');const message=existing(id).log[messageId];if(!message||message.kind!=='tool')throw Error('Saved replay not found');let entry;try{entry=JSON.parse(message.text)}catch{throw Error('Saved replay is unreadable')}if(entry?.name!=='replay_crypto_threshold_portfolio'||entry.payload?.schema!=='free-crypto-portfolio/v1'||!entry.args)throw Error('Saved replay not found');return entry;}
 return {open,list,recover,readMessage,savedPortfolio,compact,close(){controller.abort();for(const memory of sessions.values())memory.close();sessions.clear();}};
}
