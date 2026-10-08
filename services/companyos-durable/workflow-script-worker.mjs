import { parentPort, workerData } from 'node:worker_threads';
import vm from 'node:vm';

// Only serialized strings cross the context boundary. No worker/host functions,
// promises, errors or prototypes are ever exposed to user code.
const context = vm.createContext(Object.create(null), { codeGeneration: { strings: false, wasm: false } });
const bootstrap = `
  let outbound = [], pending = new Map(), sequence = 0, finished = false;
  const args = JSON.parse(${JSON.stringify(JSON.stringify(workerData.args ?? null))});
  const unavailable = () => { throw new Error('Nondeterminism is unavailable in workflow scripts'); };
  globalThis.Date = undefined; Math.random = unavailable;
  const checkJSON = (value, seen = new Set()) => {
    if (value === null || typeof value === 'string' || typeof value === 'boolean') return;
    if (typeof value === 'number' && Number.isFinite(value)) return;
    if (typeof value !== 'object' || seen.has(value)) throw new Error('Workflow values must be finite JSON data');
    const proto = Object.getPrototypeOf(value);
    if (proto !== Object.prototype && proto !== Array.prototype && proto !== null) throw new Error('Workflow values must be plain JSON data');
    if (Object.getOwnPropertySymbols(value).length) throw new Error('Workflow symbol keys are unsupported');
    seen.add(value);
    if (Array.isArray(value)) {
      for (let i = 0; i < value.length; i++) {if (!(i in value)) throw new Error('Workflow sparse arrays are unsupported');checkJSON(value[i],seen);}
    } else for (const key of Object.keys(value)) checkJSON(value[key],seen);
    seen.delete(value);
  };
  const request = (method, value) => new Promise((resolve, reject) => {
    checkJSON(value); const id = sequence++; pending.set(id, {resolve, reject}); outbound.push({id, method, value});
  });
  const phase = title => outbound.push({method:'phase', value:String(title)});
  const log = message => outbound.push({method:'log', value:String(message)});
  const agent = (prompt, opts = {}) => request('agent', {prompt, opts});
  const parallel = async thunks => {
    if (!Array.isArray(thunks) || thunks.length > 4096) throw new Error('Invalid parallel items');
    return Promise.all(thunks.map(async thunk => { try { return await thunk(); } catch { return null; } }));
  };
  const pipeline = async (items, ...stages) => {
    if (!Array.isArray(items) || items.length > 4096) throw new Error('Invalid pipeline items');
    return parallel(items.map((item, index) => async () => {
      let value = item; for (const stage of stages) value = await stage(value, item, index); return value;
    }));
  };
  const budget = Object.freeze({total:null, spent:()=>0, remaining:()=>Infinity});
`;
vm.runInContext(bootstrap, context, { timeout: 1000 });
parentPort.on('message', message => {
  const serialized = JSON.stringify(message);
  try {
    vm.runInContext(`{ const m = JSON.parse(${JSON.stringify(serialized)}); const p = pending.get(m.id);
      if (p) { pending.delete(m.id); m.error ? p.reject(new Error(m.error)) : p.resolve(m.value); } }`, context, { timeout: 1000 });
  } catch (error) { parentPort.postMessage({type:'error', error:error.message}); }
});
const source = workerData.script.replace(/\bexport\s+const\s+meta\s*=/, 'const meta =');
try {
  vm.runInContext(`(async()=>{${source}\n})().then(value=>{
    if(pending.size) throw new Error('Un-awaited agent calls');
    checkJSON(value === undefined ? null : value);
    outbound.push({method:'done',value: value === undefined ? null : value}); finished=true;
  }).catch(error=>{outbound.push({method:'error',value:String(error.message)});finished=true;});`, context, { timeout: 1000 });
} catch (error) { parentPort.postMessage({type:'error', error:error.message}); }
function flush() {
  try {
    const payload = vm.runInContext('JSON.stringify(outbound.splice(0))', context, {timeout:1000});
    for (const message of JSON.parse(payload)) parentPort.postMessage(message);
    if (!vm.runInContext('finished', context, {timeout:1000})) setImmediate(flush);
  } catch (error) { parentPort.postMessage({type:'error',error:error.message}); }
}
flush();
