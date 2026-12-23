// run_code (2026-11-08): run a short JavaScript program that calls read-only research tools and computes over their
// results, when one tool call cannot answer. The program runs in a separate Node process under the permission model
// (no file access beyond its own entry, no child processes, no workers) inside a vm context holding only `tool` and
// `log`. Node's permission model does not restrict network access, so the process could reach the network, but it holds
// no credentials and every research tool call still goes through this parent, which allows read-only tools only.
// The vm is not the boundary (code can reach the child's process object through any host function); the process
// permissions are: on 2026-11-08 an escaped program still got ERR_ACCESS_DENIED reading or writing files, spawning or
// starting a worker, and saw an empty environment (market-desk/tests/desk-tools.test.mjs keeps that checked).
// Budgets: wall time, tool calls and result size. Every tool call is returned as a receipt.
import { fork } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const CHILD = fileURLToPath(new URL('./code-sandbox-child.mjs', import.meta.url));
/** One line about an inner result: its kind, the sizes of its lists and a few scalars. */
export function tapDigest(value) {
  if (!value || typeof value !== 'object') return String(value).slice(0, 120);
  const parts = [value.kind || value.schema, ...Object.entries(value).filter(([, v]) => Array.isArray(v)).slice(0, 3).map(([k, v]) => `${k}: ${v.length}`), ...Object.entries(value).filter(([k, v]) => typeof v === 'number' && !/_at$|time/.test(k)).slice(0, 3).map(([k, v]) => `${k} ${+v.toPrecision(6)}`)];
  return parts.filter(Boolean).join(' · ').slice(0, 200);
}

export function createCodeRunner({ runTool, readOnlyTools, now = () => Date.now(), evidence = null }) {
  // Tapped calls: each inner tool call is kept as evidence (its receipt carries the handle and a one-line digest) and,
  // when the turn passes onTap, shown in the turn's progress rows while the program runs.
  async function runCode({ code, timeout_ms = 20_000, max_calls = 12, signal, onTap = () => {} } = {}) {
    const source = String(code ?? '');
    if (!source.trim() || source.length > 20_000) throw new Error('code must be 1–20,000 characters of JavaScript (an async function body; return the result)');
    const wall = Math.min(Math.max(Number(timeout_ms) || 20_000, 1000), 60_000), calls = Math.min(Math.max(Number(max_calls) || 12, 1), 40);
    const allowed = new Set(readOnlyTools().filter(n => n !== 'run_code')), receipts = [], logs = [], started = now();
    const child = fork(CHILD, [], { execArgv: ['--permission', `--allow-fs-read=${CHILD}`], env: {}, serialization: 'json', stdio: ['ignore', 'ignore', 'pipe', 'ipc'] });
    let stderr = '';
    child.stderr.on('data', d => { stderr = (stderr + d).slice(-2000); });
    return new Promise(resolve => {
      let settled = false;
      const finish = result => {
        if (settled) return;
        settled = true; clearTimeout(timer); signal?.removeEventListener?.('abort', onAbort);
        if (child.connected) child.disconnect();
        child.kill('SIGKILL');
        const text = JSON.stringify(result.value ?? null), truncated = text.length > 20_000;
        resolve({ kind: 'code_run', ok: result.ok, error: result.error ?? null, result: truncated ? text.slice(0, 20_000) : result.value ?? null, truncated, logs: logs.slice(0, 50), receipts, elapsed_ms: now() - started,
          budget: { timeout_ms: wall, max_calls: calls, calls_used: receipts.length },
          note: result.ok && result.value == null ? 'The program returned no value, so nothing it computed can be cited: return the figures from the function body.' : 'Computed by model-written code over read-only tool results; each tool call is listed in receipts with its arguments and size. The code ran in an isolated Node process with no file access; check the receipts before relying on the result.' });
      };
      const timer = setTimeout(() => finish({ ok: false, error: `stopped after ${wall} ms (time budget)` }), wall);
      const onAbort = () => finish({ ok: false, error: 'cancelled' });
      signal?.addEventListener?.('abort', onAbort);
      child.on('exit', (codeNum, sig) => finish({ ok: false, error: `the code process exited (${sig || codeNum})${stderr ? `: ${stderr.trim().split('\n').at(-1)}` : ''}` }));
      child.on('error', e => finish({ ok: false, error: e.message }));
      child.on('message', async m => {
        if (m?.type === 'log') { if (logs.length < 200) logs.push(m.text); return; }
        if (m?.type === 'done') return finish(m);
        if (m?.type !== 'call') return;
        const receipt = { n: receipts.length + 1, tool: m.name, args: m.args ?? {} };
        receipts.push(receipt);
        const reply = payload => { if (child.connected) child.send({ type: 'result', id: m.id, ...payload }); };
        if (receipts.length > calls) { receipt.ok = false; receipt.error = 'tool-call budget spent'; return reply({ ok: false, error: `tool-call budget of ${calls} spent` }); }
        if (!allowed.has(m.name)) { receipt.ok = false; receipt.error = 'not a read-only research tool'; return reply({ ok: false, error: `${m.name} is not a read-only research tool` }); }
        const t0 = now(), tapId = `run_code-${started}-${receipt.n}`;
        onTap({ type: 'tool_progress', id: tapId, label: `run_code → ${m.name}`, status: 'running', tool: m.name });
        try {
          const value = await runTool(m.name, m.args ?? {}, signal);
          receipt.ms = now() - t0; receipt.ok = !value?.error; receipt.bytes = JSON.stringify(value ?? null).length; if (value?.error) receipt.error = String(value.error).slice(0, 200);
          if (receipt.ok && evidence && !(receipt.evidence_id = evidence.put({ tool: m.name, args: m.args ?? {}, payload: value }))) throw Error('Could not retain tool evidence');
          receipt.digest = tapDigest(value);
          onTap({ type: 'tool_progress', id: tapId, label: `run_code → ${m.name}`, status: receipt.ok ? 'done' : 'failed', tool: m.name });
          reply({ ok: true, value });
        } catch (e) { receipt.ms = now() - t0; receipt.ok = false; receipt.error = String(e.message || e).slice(0, 200); onTap({ type: 'tool_progress', id: tapId, label: `run_code → ${m.name}`, status: 'failed', tool: m.name }); reply({ ok: false, error: receipt.error }); }
      });
      child.send({ type: 'run', code: source, syncTimeoutMs: Math.min(wall, 5000) });
    });
  }
  const tools = ({ emit } = {}) => [{ name: 'run_code', description: 'Run a short JavaScript async function body that calls read-only research tools with `await tool(name, args)` and returns a computed result (log() prints). Use only when one tool cannot answer, for example combining several series or a custom statistic. Isolated process, no files; budgets: timeout_ms up to 60,000 and max_calls up to 40. Returns the result, logs and a receipt per tool call.',
    inputSchema: { type: 'object', properties: { code: { type: 'string', maxLength: 20000 }, timeout_ms: { type: 'integer', minimum: 1000, maximum: 60000 }, max_calls: { type: 'integer', minimum: 1, maximum: 40 } }, required: ['code'], additionalProperties: false }, handler: args => runCode({ ...args, ...(emit ? { onTap: emit } : {}) }) }];
  return { tools, runCode };
}
