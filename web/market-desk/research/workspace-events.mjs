// One private SSE stream per page. Observe committed desk/card database writes, including writes by another
// collector process; send invalidations only. Reading card health must never trigger another source read.
import {watch,existsSync} from 'node:fs';
import {join} from 'node:path';

const DESK_FILES=/^(watches|jobs|ideas)\.sqlite(?:-(?:wal|shm|journal))?$/;
const CARD_FILE=/^research-cards\.sqlite(?:-(?:wal|shm|journal))?$/;
const HEADER_FIELDS=['active_watches','unseen_alerts','jobs_running','open_ideas'];
export function createWorkspaceEvents({home,deskState,cards,watchImpl=watch}){
 const clients=new Set(),files=new Map();let watcher=null,heartbeat=null,pending=null,deskDirty=false,cardsDirty=false,deskKey='',versions=new Map();
 const headerKey=()=>{const state=deskState();return JSON.stringify(HEADER_FIELDS.map(k=>state[k]??0))};
 const cardVersions=()=>new Map(cards().cards.map(c=>[c.id,c.version]));
 const send=(event,data)=>{const frame=`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;for(const res of clients)res.write(frame)};
 function flush(){pending=null;
  try{
   if(deskDirty){deskDirty=false;const next=headerKey();if(next!==deskKey){deskKey=next;send('desk-changed',{})}}
   if(cardsDirty){cardsDirty=false;const next=cardVersions(),ids=[...new Set([...versions.keys(),...next.keys()])].filter(id=>versions.get(id)!==next.get(id));versions=next;if(ids.length)send('cards-changed',{card_ids:ids})}
  }catch{shutdown()}
 }
 // macOS directory notifications can wait until an open WAL file is closed. Watch each database/WAL directly;
 // the directory listener adds a newly created journal/WAL to the same shared subscription.
 function watchFiles(){for(const base of ['watches','jobs','ideas','research-cards'])for(const suffix of ['', '-wal','-journal']){const name=base+'.sqlite'+suffix,path=join(home,name);if(!files.has(name)&&existsSync(path)){try{const listener=watchImpl(path,{persistent:false},event=>{if(event==='rename'){listener.close();files.delete(name)}changed(event,name)});listener.on('error',shutdown);files.set(name,listener)}catch(error){if(error.code!=='ENOENT')throw error}}}}
 function changed(_event,file){try{watchFiles()}catch{shutdown();return}const name=file?.toString();deskDirty ||= !name||DESK_FILES.test(name);cardsDirty ||= !name||CARD_FILE.test(name);if((deskDirty||cardsDirty)&&!pending)pending=setTimeout(flush,50)}
 function stopWatching(){clearTimeout(pending);clearInterval(heartbeat);pending=heartbeat=null;watcher?.close();watcher=null;for(const file of files.values())file.close();files.clear();deskDirty=cardsDirty=false}
 function shutdown(){stopWatching();for(const res of clients)res.end();clients.clear()}
 function connect(req,res){
  try{if(!watcher){deskKey=headerKey();versions=cardVersions();watcher=watchImpl(home,{persistent:false},changed);watcher.on('error',shutdown);watchFiles();
    // SSE comments keep the connection alive. This clock reads no state and fetches no source data.
    heartbeat=setInterval(()=>{for(const client of clients)client.write(': keepalive\n\n')},25_000);heartbeat.unref?.()}}
  catch{stopWatching();res.writeHead(503).end();return}
  res.writeHead(200,{'Content-Type':'text/event-stream; charset=utf-8','Cache-Control':'no-store','Connection':'keep-alive'});clients.add(res);res.write(': connected\nretry: 2000\n\n');
  res.once('close',()=>{clients.delete(res);if(!clients.size)stopWatching()});
 }
 return {connect,close:shutdown};
}
