// Host capability injected into the portable source factory. No shell or arbitrary Python execution.
import {spawn} from 'node:child_process';
import {createInterface} from 'node:readline';
import {mkdirSync,existsSync} from 'node:fs';
import {homedir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

export function createYfinanceReader({home,env=process.env,now=()=>Date.now(),spawnImpl=spawn}={}){
  const python=env.RESEARCH_YFINANCE_PYTHON || env.THELMA_RESEARCH_PYTHON || join(homedir(),'alloiq-replica/.venv/bin/python3');
  const cache=new Map(),inflight=new Map(),waiting=new Map();let child=null,sequence=0,closed=false;
  function start(){
    if(child)return;
    if(closed)throw Error('yfinance reader is closed');
    if(!existsSync(python))throw Error('Set RESEARCH_YFINANCE_PYTHON to a Python environment containing yfinance');
    const location=join(home,'source-caches/yfinance');mkdirSync(location,{recursive:true,mode:0o700});
    const process=spawnImpl(python,['-B',fileURLToPath(new URL('./yfinance-worker.py',import.meta.url)),location],{stdio:['pipe','pipe','pipe'],env:{...env,PYTHONDONTWRITEBYTECODE:'1'}});child=process;
    // Dependency logs can be verbose and include URLs. Drain them; expose typed failures only.
    process.stderr.resume();
    const rejectAll=()=>{if(child!==process)return;child=null;for(const p of waiting.values()){clearTimeout(p.timer);p.reject(Error('yfinance worker exited; request outcome unavailable'))}waiting.clear()};
    process.once('error',rejectAll);process.once('exit',rejectAll);
    const lines=createInterface({input:process.stdout});
    lines.on('line',line=>{
      if(line.length>16*1024*1024){process.kill();return}
      let value;try{value=JSON.parse(line)}catch{process.kill();return}
      const p=waiting.get(value.id);if(!p)return;waiting.delete(value.id);clearTimeout(p.timer);
      if(value.error)p.reject(Error(`yfinance worker: ${value.error}`));else p.resolve(value.result);
    });
  }
  async function read(args){
    const key=JSON.stringify(args),hit=cache.get(key);
    if(hit && now()<hit.expires)return {...structuredClone(hit.value),cache:{hit:true,ttl_ms:30000}};
    if(inflight.has(key))return structuredClone(await inflight.get(key));
    if(waiting.size>=1)throw Error('yfinance reader is busy; batch symbols in one request');
    start();const id=++sequence;
    const work=new Promise((resolve,reject)=>{
      const timer=setTimeout(()=>{waiting.delete(id);reject(Error('yfinance request exceeded 45 seconds'));child?.kill()},45000);
      waiting.set(id,{resolve,reject,timer});
      child.stdin.write(JSON.stringify({id,args})+'\n',error=>{if(error){const p=waiting.get(id);if(p){waiting.delete(id);clearTimeout(timer);reject(Error('yfinance worker input closed'))}}});
    }).then(value=>{if(!value?.rows?.length)throw Error('yfinance returned no successful symbols');if(!value.partial){if(cache.size>=32)cache.delete(cache.keys().next().value);cache.set(key,{value,expires:now()+30000})}return {...value,cache:{hit:false,ttl_ms:30000}}});
    inflight.set(key,work);try{return structuredClone(await work)}finally{inflight.delete(key)}
  }
  return {read,warm(){if(existsSync(python))start()},close(){closed=true;child?.stdin.end();child?.kill();cache.clear()}};
}
