import { withoutAbortSignal } from '@earendil-works/chord/context';
import { Worker } from 'node:worker_threads';

export async function runWorkflowScript({ script, args, api, ctx, subagents, maxWorkers = 4, maxAgents = 64, timeoutMs = 300000 }) {
  if (typeof script !== 'string' || !script.trim() || script.length > 512 * 1024) throw new Error('Invalid workflow script');
  if (!Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 3600000) throw new Error('Invalid workflow timeout');
  const signal = ctx.abortSignal;
  if (signal?.aborted) throw new Error('Workflow aborted', {cause:signal.reason});
  const cleanupCtx = withoutAbortSignal(ctx);
  const cleanup = new Map();
  const cleanChild = id => {
    if (!cleanup.has(id)) cleanup.set(id, (async () => {
      try {if (subagents.stop) await subagents.stop(api.conversationId, id, cleanupCtx);}
      finally {await subagents.result(api.conversationId, id, cleanupCtx, {wait:true});}
    })());
    return cleanup.get(id);
  };
  const worker = new Worker(new URL('./workflow-script-worker.mjs', import.meta.url), {
    workerData: {script, args}, resourceLimits: {maxOldGenerationSizeMb:64, maxYoungGenerationSizeMb:16, stackSizeMb:4},
  });
  const queue = [], owned = [], work = [], events = [], failures = [];
  let active = 0, calls = 0, closed = false;
  async function execute(message) {
    const {prompt, opts} = message.value;
    if (typeof prompt !== 'string' || !prompt.trim()) throw new Error('Every agent requires a nonempty prompt');
    const allowed = ['label','phase','name','model','tools','agentType','effort','isolation'];
    for (const key of Object.keys(opts)) if (!allowed.includes(key)) throw new Error(`Unsupported agent option: ${key}`);
    const key = `workflow-script:${api.taskId}:${message.id}`;
    const specification = JSON.stringify({prompt, opts});
    let record = await api.memo(key, ctx);
    if (record && record.specification !== specification) throw new Error('Workflow replay diverged');
    if (!record) {
      const { label, phase, agentType, effort, ...options } = opts;
      if (effort !== undefined) throw new Error('Unsupported agent option: effort');
      if (agentType !== undefined) options.subagent_type = agentType;
      const child = await subagents.spawn(api.conversationId, {...options, name:label ?? options.name, prompt,
        notify:false, run_in_background:true, requestId:key}, ctx);
      owned.push(child.id);
      if (closed) {
        await cleanChild(child.id);
        throw new Error('Workflow ended during agent admission');
      }
      record = await api.memo(key, {id:child.id, specification}, ctx);
    } else owned.push(record.id);
    if (closed) {await cleanChild(record.id);throw new Error('Workflow ended during agent admission');}
    const result = await subagents.result(api.conversationId, record.id, ctx, {wait:true});
    if (result.status !== 'completed') { failures.push({id:record.id, status:result.status}); return null; }
    return result.text ?? result.result ?? '';
  }
  let finish, fail;
  const done = new Promise((resolve, reject) => {finish=resolve;fail=reject;});
  const pump = () => {
    while (!closed && active < maxWorkers && queue.length) {
      const message = queue.shift(); active++;
      const task = execute(message).then(value => {if (!closed) worker.postMessage({id:message.id,value});}, error => {
        failures.push({error:error.message}); if (!closed) worker.postMessage({id:message.id,error:error.message});
      }).finally(() => {active--;pump();});
      work.push(task);
    }
  };
  worker.on('message', message => {
    if (closed) return;
    if (message.method === 'agent') {
      if (++calls > maxAgents) {fail(new Error('Workflow agent limit exceeded'));return;}
      queue.push(message);pump();
    } else if (message.method === 'done') finish(message.value);
    else if (message.type === 'error' || message.method === 'error') fail(new Error(message.error ?? message.value));
    else if (['phase','log'].includes(message.method)) {
      if (events.length >= 4096) fail(new Error('Workflow event limit exceeded'));
      else events.push({type:message.method,value:message.value});
    }
  });
  worker.on('error', fail);
  worker.on('exit', code => {if (!closed) fail(new Error(`Workflow worker exited (${code})`));});
  const timer = setTimeout(() => fail(new Error('Workflow deadline exceeded')), timeoutMs);
  const onAbort = () => fail(new Error('Workflow aborted', {cause:signal.reason}));
  signal?.addEventListener('abort', onAbort, {once:true});
  if (signal?.aborted) onAbort();
  let value, error;
  try {value = await done;} catch (caught) {error=caught;}
  finally {
    closed=true; signal?.removeEventListener('abort', onAbort); clearTimeout(timer); await worker.terminate();
    // On coordinator failure cancel owned children before joining admitted work.
    if (error) await Promise.allSettled(owned.map(cleanChild));
    await Promise.allSettled(work);
  }
  if (error) throw error;
  return {status:failures.length ? 'failed':'completed', result:value, events, failures, agents:owned};
}
