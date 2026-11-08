// Threshold handoffs (2026-11-08). When a research conversation's context reaches its threshold, the harness hands it
// to a fresh conversation as a structured packet instead of letting quality rot or summarizing the transcript: the
// open questions and current stances (written by one model call, each stance citing evidence handles from this
// conversation and nothing else), the live watches, the key receipts as evidence handles, frozen hypotheses and pins.
// The continuation reads the packet and zooms handles as it needs them. The same packet shape carries a background
// job: a study gets its inputs as handles and returns a sub-run whose result is a handle too.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

export const PACKET_SCHEMA = 'research-handoff/v1';

/** Whether a provider call's usage crosses the handoff threshold. */
export function crossesThreshold(usage, { fraction = 0.6, tokens = 150_000 } = {}) {
  const used = Number(usage?.input_tokens);
  if (!Number.isFinite(used)) return false;
  const window = Number(usage?.context_window);
  return Number.isFinite(window) && window > 0 ? used >= window * fraction : used >= tokens;
}

/** Keep only what the model may write: short open questions, and stances that cite this conversation's handles. */
export function checkAuthored(value, handles) {
  const allowed = new Set(handles);
  const open = (Array.isArray(value?.open_questions) ? value.open_questions : []).map(q => String(q).replace(/\s+/g, ' ').trim().slice(0, 240)).filter(Boolean).slice(0, 8);
  const stances = (Array.isArray(value?.stances) ? value.stances : []).map(s => ({ statement: String(s?.statement ?? '').replace(/\s+/g, ' ').trim().slice(0, 300), evidence_ids: [...new Set((Array.isArray(s?.evidence_ids) ? s.evidence_ids : []).filter(id => allowed.has(id)))] }))
    .filter(s => s.statement && s.evidence_ids.length).slice(0, 6);
  return { open_questions: open, stances };
}

/** The packet as the continuation's system message: handles, not prose. */
export function renderPacket(p) {
  const lines = [`Handoff packet ${p.id} from conversation ${p.from_thread} (${p.reason}). Continue from it; zoom_evidence any handle you need instead of re-running tools.`];
  if (p.open_questions.length) lines.push('Open questions:', ...p.open_questions.map(q => `- ${q}`));
  if (p.stances.length) lines.push('Current stances (each with its evidence):', ...p.stances.map(s => `- ${s.statement} [${s.evidence_ids.join(', ')}]`));
  if (p.receipts.length) lines.push('Key receipts:', ...p.receipts.map(r => `- ${r.id}: ${r.tool} ${JSON.stringify(r.args).slice(0, 100)}`));
  if (p.watches.length) lines.push('Live watches:', ...p.watches.map(w => `- ${w.name} (${w.kind}, ${w.condition.op} ${w.condition.value}, last ${w.last_value ?? 'n/a'})`));
  if (p.hypotheses.length) lines.push('Frozen hypotheses:', ...p.hypotheses.map(h => `- ${h.id}: ${h.statement}`));
  if (p.pins.length) lines.push('Pinned evidence:', ...p.pins.map(x => `- ${x.id}: ${x.title}`));
  return lines.join('\n');
}

export function createHandoffs({ home, evidence, desk = {}, now = () => Date.now() }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'handoffs.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec('CREATE TABLE IF NOT EXISTS handoffs (id TEXT PRIMARY KEY, from_thread TEXT, to_thread TEXT, kind TEXT NOT NULL, packet TEXT NOT NULL, created_at INTEGER NOT NULL)');

  /** Write the packet for a conversation at its threshold; one model call authors the open questions and stances. */
  async function write({ threadId, transcript = [], reason = 'context threshold', modelCall }) {
    const receipts = evidence.list({ threadId, limit: 24 }), handles = receipts.map(r => r.id);
    let authored = { open_questions: [], stances: [] }, author_error = null;
    if (modelCall) {
      try {
        const turns = transcript.slice(-12).map(m => `${m.role === 'user' ? 'Q' : 'A'}: ${String(m.content).slice(0, 600)}`).join('\n');
        const reply = await modelCall({ tools: [], messages: [
          { role: 'system', content: 'Write the handoff for a research conversation that is moving to a fresh context. Reply with JSON only: {"open_questions":["..."],"stances":[{"statement":"...","evidence_ids":["ev_..."]}]}. Open questions: what is still unanswered or being watched. Stances: what the conversation currently concludes, each citing at least one evidence handle from the list; no figures that are not in that evidence. At most 8 questions and 6 stances.' },
          { role: 'user', content: `Conversation:\n${turns}\n\nEvidence handles:\n${receipts.map(r => `${r.id}: ${r.tool} ${JSON.stringify(r.args).slice(0, 100)}`).join('\n') || '(none)'}` }] }, { effort: 'medium' });
        const match = /\{[\s\S]*\}/.exec(String(reply?.content ?? ''));
        authored = checkAuthored(match ? JSON.parse(match[0]) : null, handles);
      } catch (e) { author_error = String(e.message || e).slice(0, 200); }
    }
    const packet = { schema: PACKET_SCHEMA, id: randomUUID(), kind: 'handoff', reason, from_thread: threadId, to_thread: randomUUID(), created_at: Math.floor(now() / 1000), ...authored, author_error,
      receipts, watches: desk.watches?.listWatches?.().watches?.map(w => ({ id: w.id, name: w.name, kind: w.kind, condition: w.condition, last_value: w.last_value })) ?? [],
      hypotheses: desk.research?.list?.().hypotheses?.map(h => ({ id: h.id, statement: h.statement })) ?? [], pins: desk.memory?.listPins?.().pins?.map(p => ({ id: p.id, title: p.title })) ?? [] };
    db.prepare('INSERT INTO handoffs (id, from_thread, to_thread, kind, packet, created_at) VALUES (?, ?, ?, ?, ?, ?)').run(packet.id, threadId, packet.to_thread, 'handoff', JSON.stringify(packet), now());
    return packet;
  }
  const forThread = threadId => { const r = db.prepare("SELECT packet FROM handoffs WHERE to_thread=? AND kind='handoff' ORDER BY created_at DESC LIMIT 1").get(String(threadId ?? '')); return r ? JSON.parse(r.packet) : null; };

  // A job packet: a study run in the background on data given by handle, returning a sub-run kept as a handle.
  const TASKS = { series_label_stats: 'labelStats', series_rule_search: 'ruleSearch', series_backtest: 'backtest', series_regimes: 'regimes' };
  function startJob({ task, evidence_id, args = {}, threadId = null }) {
    if (!desk.jobs || !desk.compute) throw new Error('This desk cannot run packet jobs');
    if (!TASKS[task]) throw new Error(`task must be one of ${Object.keys(TASKS).join(', ')}`);
    const input = evidence.get(evidence_id), rows = input.payload?.rows;
    if (!Array.isArray(rows) || rows.length < 120) throw new Error(`${evidence_id} holds no series of 120+ rows (a get_series result is one)`);
    const packet = { schema: PACKET_SCHEMA, id: randomUUID(), kind: 'job', task, inputs: [evidence.describe(evidence_id)], args, from_thread: threadId, created_at: Math.floor(now() / 1000) };
    db.prepare('INSERT INTO handoffs (id, from_thread, to_thread, kind, packet, created_at) VALUES (?, ?, NULL, ?, ?, ?)').run(packet.id, threadId, 'job', JSON.stringify(packet), now());
    const job = desk.jobs.start('packet', `${task} on ${input.payload.symbol ?? evidence_id}`, async () => {
      const result = desk.compute[TASKS[task]](rows.map(r => ({ time: r.time, close: r.close })), args);
      const resultId = evidence.put({ tool: task, args: { packet: packet.id, ...args }, payload: { kind: `${task}_subrun`, packet_id: packet.id, input: evidence_id, ...result }, threadId });
      return { packet_id: packet.id, input: evidence_id, result_evidence_id: resultId, summary: Object.fromEntries(Object.entries(result).filter(([, v]) => typeof v !== 'object' || v === null).slice(0, 12)) };
    });
    return { kind: 'job', job, packet, note: 'A sub-run on the data behind the handle; job_status shows it, and its result is kept as a handle to zoom.' };
  }

  const schema = (props, required = []) => ({ type: 'object', properties: props, required, additionalProperties: false });
  const tools = ({ threadId } = {}) => [
    { name: 'handoff_packet', description: 'Read the handoff packet this conversation continues from (open questions, stances with evidence handles, receipts, watches, hypotheses, pins), if it has one.', inputSchema: schema({}), annotations: { readOnlyHint: true }, handler: () => forThread(threadId) ?? { kind: 'handoff_packet', none: true, note: 'This conversation did not start from a handoff.' } },
    { name: 'packet_job', description: 'Run a series study in the background on data already fetched, given by its evidence handle (a get_series result): series_label_stats, series_rule_search, series_backtest or series_regimes with their usual arguments. Returns a job; its result is a sub-run kept as a handle.', inputSchema: schema({ task: { type: 'string', enum: Object.keys(TASKS) }, evidence_id: { type: 'string', pattern: '^ev_[0-9a-f]{16}$' }, args: { type: 'object' } }, ['task', 'evidence_id']), handler: a => startJob({ ...a, threadId }) },
  ];
  /** Stances recent handoffs carried, each with the evidence handles it cites (for the desk state's dreaming pass). */
  const recentStances = ({ days = 14, limit = 20 } = {}) => db.prepare("SELECT packet FROM handoffs WHERE kind='handoff' AND created_at >= ? ORDER BY created_at DESC LIMIT 50").all(now() - days * 86400_000)
    .flatMap(r => { const p = JSON.parse(r.packet); return (p.stances ?? []).map(s => ({ statement: s.statement, evidence_ids: s.evidence_ids, packet: p.id, from_thread: p.from_thread })); }).slice(0, limit);
  return { write, forThread, recentStances, startJob, tools, render: renderPacket, close: () => db.close() };
}
