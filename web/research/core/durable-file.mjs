import{openSync,closeSync,fsyncSync,writeFileSync,renameSync,unlinkSync}from'node:fs';
import{dirname}from'node:path';
import{randomUUID}from'node:crypto';
export function syncPath(path){const fd=openSync(path,'r');try{fsyncSync(fd)}finally{closeSync(fd)}}
export function durableWrite(path,data){const tmp=`${path}.${randomUUID()}.tmp`;try{writeFileSync(tmp,data,{flag:'wx',mode:0o600,flush:true});renameSync(tmp,path);syncPath(dirname(path))}finally{try{unlinkSync(tmp)}catch(e){if(e.code!=='ENOENT')throw e}}}
