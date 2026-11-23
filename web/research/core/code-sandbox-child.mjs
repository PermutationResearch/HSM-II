// The child side of run_code (2026-11-08). It runs under Node's permission model with read access to this file only:
// no files, no child processes, no workers. The model's code runs in a fresh vm context that holds only `tool`, `log`
// and the language built-ins; every tool call goes to the parent over IPC, which decides whether it is allowed.
import vm from 'node:vm';

let next = 0;
const pending = new Map();
const send = message => process.send(message);
process.on('message', async message => {
  if (message?.type === 'result') {
    const p = pending.get(message.id);
    if (!p) return;
    pending.delete(message.id);
    if (message.ok) p.resolve(message.value); else p.reject(new Error(message.error));
    return;
  }
  if (message?.type !== 'run') return;
  const tool = (name, args = {}) => new Promise((resolve, reject) => { const id = ++next; pending.set(id, { resolve, reject }); send({ type: 'call', id, name: String(name), args }); });
  const log = (...parts) => send({ type: 'log', text: parts.map(p => (typeof p === 'string' ? p : JSON.stringify(p))).join(' ').slice(0, 2000) });
  const context = vm.createContext({ tool, log, console: { log } }, { codeGeneration: { strings: false, wasm: false } });
  try {
    const value = await vm.runInContext(`(async () => {\n${message.code}\n})()`, context, { timeout: message.syncTimeoutMs, filename: 'research-code.js' });
    send({ type: 'done', ok: true, value: value === undefined ? null : JSON.parse(JSON.stringify(value)) });
  } catch (error) {
    send({ type: 'done', ok: false, error: String(error?.message || error).slice(0, 1000) });
  }
});
