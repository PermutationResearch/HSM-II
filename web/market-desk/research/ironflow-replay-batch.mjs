const DAY=86400000;
export function archiveShardPlan(name,start,inventory){
  const match=/^archive-(\d+)\.jsonl$/.exec(name),market=start?.market;
  if(!match||start?.type!=='start'||start.source!=='0xArchive'||String(market?.id)!==match[1]||!Number.isFinite(start.requestedStart)||!Number.isFinite(market.expiry)||start.requestedStart>=market.expiry)throw Error('Invalid archive identity or window');
  const days=[];
  for(let t=Math.floor(start.requestedStart/DAY)*DAY;t<market.expiry;t+=DAY)days.push(new Date(t).toISOString().slice(0,10));
  if(days.length>2)throw Error('Archive spans more than two UTC shards');
  const shards=days.map(day=>{const name=`data/fills/${day}.parquet`,matches=inventory.siblings.filter(s=>s.rfilename===name),entry=matches[0];if(matches.length!==1||!Number.isSafeInteger(entry.size)||entry.size<=0||entry.size>32*1024*1024||!/^[0-9a-f]{64}$/.test(entry.lfs?.sha256??''))throw Error(`Missing or invalid inventory entry ${name}`);return {day,size:entry.size,sha256:entry.lfs.sha256};});
  return {id:match[1],shards};
}
