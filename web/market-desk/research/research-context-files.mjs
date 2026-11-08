// Virtual, read-only projections. Paths are identifiers; they are never resolved on disk.
export function createResearchContextFiles({threadId,memory,monitorStatus,now=()=>Math.floor(Date.now()/1000)}){
 if(typeof threadId!=='string'||!threadId||!Array.isArray(memory?.log)||typeof monitorStatus!=='function')throw Error('A current conversation and monitor store are required');
 const entries={
  '/':[{path:'/logs',type:'directory'},{path:'/state',type:'directory'}],
  '/logs':[{path:'/logs/current.json',type:'file',description:'Current conversation tool activity'}],
  '/state':[{path:'/state/research-monitor.json',type:'file',description:'Local research monitor status'}],
 };
 return ({action,path,offset=0,limit=25}={})=>{
  if(!['list','read'].includes(action))throw Error('Context views are read-only');
  if(!Number.isSafeInteger(offset)||offset<0||!Number.isSafeInteger(limit)||limit<1||limit>50)throw Error('Offset must be non-negative and limit must be 1–50');
  if(action==='list'&&Object.hasOwn(entries,path))return {path,entries:entries[path],note:'Virtual read-only views; no filesystem state is authoritative.'};
  if(action==='read'&&path==='/logs/current.json'){
   const toolRows=memory.log.filter(row=>row.kind==='tool');
   const page=toolRows.slice(offset,offset+limit).map(row=>{let name;try{name=JSON.parse(row.text)?.name}catch{}return {id:row.i,recorded_at:row.date,tool:typeof name==='string'?name.slice(0,120):'unreadable'};});
   return {path,source:'current research conversation journal',conversation_id:threadId,observed_at:now(),entries:page,next_offset:offset+page.length<toolRows.length?offset+page.length:null,note:'Tool names only; raw payloads remain in the conversation journal.'};
  }
  if(action==='read'&&path==='/state/research-monitor.json')return {path,source:'local research monitor store',observed_at:now(),products:monitorStatus().map(({product,checked_at,status,stale})=>({product,checked_at,status,stale})),note:'Read-only local monitoring projection; not PostgreSQL, an approval, or financial authority.'};
  throw Error('Context path not found');
 };
}
