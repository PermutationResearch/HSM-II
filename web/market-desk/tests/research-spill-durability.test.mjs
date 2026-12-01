import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {syncBuiltinESMExports} from 'node:module';
import {spawnSync} from 'node:child_process';
import {DatabaseSync} from 'node:sqlite';
import {tmpdir} from 'node:os';import {join} from 'node:path';
import {createEvidenceStore,evidenceHandle} from '../../research/core/evidence-store.mjs';

test('spill bytes and directory are flushed before a reference commits, including retries after EIO',()=>{
 const home=fs.mkdtempSync(join(tmpdir(),'spill-flush-')),store=createEvidenceStore({home,maxBytes:10});
 const original={write:fs.writeFileSync,sync:fs.fsyncSync,open:fs.openSync,exec:DatabaseSync.prototype.exec};let fail=true,flushed=false,directory=false,commits=0;const paths=new Map();
 const payload={text:'evidence that must survive'},id=evidenceHandle('fixture',{},JSON.stringify(payload));
 fs.writeFileSync=function(path,body,options){if(String(path).endsWith('.tmp'))assert.equal(options.flush,true);return original.write.call(this,path,body,options)};
 fs.openSync=function(path,...args){const fd=original.open(path,...args);paths.set(fd,String(path));return fd};
 fs.fsyncSync=function(fd){if(fs.fstatSync(fd).isDirectory()){if(paths.get(fd)?.endsWith('/evidence-blobs')){if(fail){fail=false;throw Object.assign(Error('injected disk error'),{code:'EIO'})}directory=true}}else flushed=true;return original.sync(fd)};
 DatabaseSync.prototype.exec=function(sql){if(sql==='COMMIT'){assert.equal(flushed,true);assert.equal(directory,true);commits++}return original.exec.call(this,sql)};syncBuiltinESMExports();
 try{assert.throws(()=>store.put({tool:'fixture',payload}),/injected disk error/);assert.equal(store.has(id),false);assert.equal(commits,0);assert.equal(fs.existsSync(join(home,'evidence-blobs',id+'.json')),true);assert.equal(store.put({tool:'fixture',payload}),id);assert.deepEqual(store.get(id).payload,payload);assert.equal(commits,1)}
 finally{fs.writeFileSync=original.write;fs.fsyncSync=original.sync;fs.openSync=original.open;DatabaseSync.prototype.exec=original.exec;syncBuiltinESMExports();store.close();fs.rmSync(home,{recursive:true,force:true})}
});

test('SIGKILL around spill publication leaves either unreferenced bytes or readable committed evidence',()=>{
 const moduleURL=new URL('../../research/core/evidence-store.mjs',import.meta.url).href;
 for(const point of ['rename','commit']){
  const home=fs.mkdtempSync(join(tmpdir(),'spill-kill-'));
  const source=`import fs from 'node:fs';import{syncBuiltinESMExports}from'node:module';import{DatabaseSync}from'node:sqlite';
   if(process.env.KILL_POINT==='rename'){const rename=fs.renameSync;fs.renameSync=(...args)=>{rename(...args);if(String(args[1]).endsWith('.json'))process.kill(process.pid,'SIGKILL')};syncBuiltinESMExports()}
   const exec=DatabaseSync.prototype.exec;DatabaseSync.prototype.exec=function(sql){const result=exec.call(this,sql);if(sql==='COMMIT'&&process.env.KILL_POINT==='commit')process.kill(process.pid,'SIGKILL');return result};
   const{createEvidenceStore}=await import(${JSON.stringify(moduleURL)});createEvidenceStore({home:process.env.SPILL_HOME,maxBytes:10}).put({tool:'fixture',payload:{text:'retained large evidence'}});`;
  try{const child=spawnSync(process.execPath,['--input-type=module','-e',source],{env:{...process.env,SPILL_HOME:home,KILL_POINT:point},timeout:15000});assert.equal(child.signal,'SIGKILL',String(child.stderr));const store=createEvidenceStore({home,maxBytes:10});try{const id=evidenceHandle('fixture',{},JSON.stringify({text:'retained large evidence'}));assert.equal(store.has(id),point==='commit');store.put({tool:'fixture',payload:{text:'retained large evidence'}});assert.equal(store.get(id).payload.text,'retained large evidence')}finally{store.close()}}
  finally{fs.rmSync(home,{recursive:true,force:true})}
 }
});
