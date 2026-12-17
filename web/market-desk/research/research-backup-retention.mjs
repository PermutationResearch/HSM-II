// Calendar retention applies to verified duplicate snapshots, never to live research stores.
const day=at=>new Date(at).toISOString().slice(0,10);
function week(at){const d=new Date(day(at)+'T00:00:00Z');d.setUTCDate(d.getUTCDate()-((d.getUTCDay()+6)%7));return day(d)}
export function backupRetention(backups,{daily=7,weekly=4}={}){
 if(!Number.isInteger(daily)||daily<1||!Number.isInteger(weekly)||weekly<0)throw Error('Invalid backup retention counts');
 const ordered=[...backups].sort((a,b)=>b.at-a.at||b.name.localeCompare(a.name)),keep=new Set(),days=new Set(),weeks=new Set();
 for(const b of ordered)if(b.verified&&days.size<daily&&!days.has(day(b.at))){days.add(day(b.at));keep.add(b.name)}
 const dailyWeeks=new Set(ordered.filter(b=>keep.has(b.name)).map(b=>week(b.at)));
 for(const b of ordered)if(b.verified&&!dailyWeeks.has(week(b.at))&&weeks.size<weekly&&!weeks.has(week(b.at))){weeks.add(week(b.at));keep.add(b.name)}
 for(const b of ordered)if(!b.verified)keep.add(b.name);
 return {policy:{daily,weekly,timezone:'UTC',weekly_scope:'older weeks not represented by daily snapshots'},keep:ordered.filter(b=>keep.has(b.name)).map(b=>b.name),prune:ordered.filter(b=>!keep.has(b.name)).map(b=>b.name)};
}
