#!/usr/bin/env node
// Judge decisions and their human labels (2026-11-08): the one place fine-tuning belongs in this stack. Every recall-
// judge verdict is logged (question, candidates, what it admitted, which model). The owner labels decisions from a
// terminal; the loop and the agent have no tool that writes a label, so the labels stay a critic held outside the loop.
// Labeled decisions export as chat-format JSONL for fine-tuning a small local judge, and a candidate judge (a local
// Ollama model) is gated against the labels: it is promoted to judge:recall only if it agrees with them at least as
// well as the judge in force, on at least MIN_LABELS decisions. State lives in <home>/judge-decisions.sqlite.
import { chmodSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { judgePrompt, parseVerdict, JUDGE_MAX_CANDIDATES } from '../core/recall-judge.mjs';

export const MIN_LABELS = 30;
const sameSet = (a, b) => a.length === b.length && a.every(x => b.includes(x));

export function createJudgeLog({ home, now = () => Date.now() }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'judge-decisions.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS judge_decisions (id TEXT PRIMARY KEY, at INTEGER NOT NULL, question TEXT NOT NULL, candidates TEXT NOT NULL, admitted TEXT NOT NULL, why TEXT, judge TEXT,
    label TEXT CHECK(label IN ('correct','wrong')), truth TEXT, labeled_at INTEGER)`);
  const parse = r => r && { ...r, candidates: JSON.parse(r.candidates), admitted: JSON.parse(r.admitted), truth: r.truth ? JSON.parse(r.truth) : null };

  /** Log one verdict: admitted is the list of candidate indices the judge let through. */
  function record({ question, candidates, admitted, why = null, judge = null }) {
    const id = randomUUID();
    db.prepare('INSERT INTO judge_decisions (id, at, question, candidates, admitted, why, judge) VALUES (?, ?, ?, ?, ?, ?, ?)')
      .run(id, Math.floor(now() / 1000), String(question).slice(0, 2000), JSON.stringify(candidates.slice(0, JUDGE_MAX_CANDIDATES).map(c => ({ question: c.question, tool: c.tool, args: c.args, ran_at: c.ran_at }))), JSON.stringify(admitted), why, judge);
    return id;
  }
  const list = ({ labeled, limit = 50 } = {}) => db.prepare(`SELECT * FROM judge_decisions ${labeled === true ? 'WHERE label IS NOT NULL' : labeled === false ? 'WHERE label IS NULL' : ''} ORDER BY at DESC LIMIT ?`).all(limit).map(parse);

  /** The owner's label: correct keeps the judge's admits as truth; wrong needs the indices that should have been admitted. */
  function label({ id, verdict, admit }) {
    const d = parse(db.prepare('SELECT * FROM judge_decisions WHERE id=?').get(String(id ?? '')));
    if (!d) throw new Error('No such decision');
    if (!['correct', 'wrong'].includes(verdict)) throw new Error('verdict is correct or wrong');
    const truth = verdict === 'correct' ? d.admitted : admit;
    if (!Array.isArray(truth) || !truth.every(i => Number.isInteger(i) && i >= 0 && i < d.candidates.length)) throw new Error(`wrong needs the indices that should have been admitted (0–${d.candidates.length - 1}), or [] for none`);
    if (verdict === 'wrong' && sameSet(truth, d.admitted)) throw new Error('that is what the judge admitted; label it correct');
    db.prepare('UPDATE judge_decisions SET label=?, truth=?, labeled_at=? WHERE id=?').run(verdict, JSON.stringify([...new Set(truth)].sort((a, b) => a - b)), Math.floor(now() / 1000), d.id);
    return parse(db.prepare('SELECT * FROM judge_decisions WHERE id=?').get(d.id));
  }

  /** Labeled decisions as chat-format fine-tuning examples: the judge's own prompt, the owner's truth as the reply. */
  const examples = () => list({ labeled: true, limit: 100000 }).map(d => ({ messages: [...judgePrompt(d.question, d.candidates), { role: 'assistant', content: JSON.stringify({ admit: d.truth, why: 'owner-labeled' }) }] }));

  /** How often a judge's admitted set equals the owner's truth on the labeled decisions. */
  async function agreement(modelCall, { limit = 500 } = {}) {
    const rows = list({ labeled: true, limit });
    let agree = 0, unusable = 0;
    for (const d of rows) {
      const reply = await modelCall({ messages: judgePrompt(d.question, d.candidates), tools: [] }, { effort: 'low' }).catch(() => null), v = parseVerdict(reply?.content, d.candidates.length);
      if (!v) { unusable++; continue; }
      if (sameSet(v.admit, d.truth)) agree++;
    }
    return { labeled: rows.length, agree, unusable, rate: rows.length ? Math.round(agree / rows.length * 1000) / 1000 : null };
  }

  /** Gate a judge:recall candidate against the labels; the incumbent judge is measured on the same decisions. */
  async function gateJudge({ store, id, callFor }) {
    const c = store.get(id);
    if (c.artifact !== 'judge:recall') throw new Error('not a judge candidate');
    const n = list({ labeled: true, limit: 100000 }).length;
    if (n < MIN_LABELS) return { decision: 'not_run', reason: `${n} labeled decisions; the owner labels at least ${MIN_LABELS} before a judge can be compared` };
    const [inc, cand] = [await agreement(callFor(store.incumbent('judge:recall').body)), await agreement(callFor(c.body))];
    const promote = cand.rate >= inc.rate, report = { artifact: 'judge:recall', incumbent: inc, candidate: cand, decision: promote ? 'promoted' : 'rejected', reason: `agreement with owner labels ${cand.rate} vs ${inc.rate} on ${n}` };
    store.decide(id, { promote, gate: report, critic_sha: `labels:${n}` });
    return report;
  }
  const counts = () => db.prepare("SELECT COUNT(*) n, SUM(label IS NOT NULL) labeled, SUM(label='wrong') wrong FROM judge_decisions").get();
  return { record, list, label, examples, agreement, gateJudge, counts, close: () => db.close() };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const { researchHome } = await import('../core/research-home.mjs');
  const log = createJudgeLog({ home: researchHome() }), [cmd, a, b, ...rest] = process.argv.slice(2);
  try {
    if (cmd === 'list') for (const d of log.list({ labeled: false, limit: 20 })) { console.log(`\n${d.id}  "${d.question.slice(0, 120)}"  judge admitted [${d.admitted.join(', ')}]`); d.candidates.forEach((c, i) => console.log(`  [${i}] ${c.question?.slice(0, 100)} → ${c.tool}`)); }
    else if (cmd === 'label') { const admitArg = rest.find(x => x.startsWith('--admit=')); const d = log.label({ id: a, verdict: b, admit: admitArg ? admitArg.slice(8).split(',').filter(Boolean).map(Number) : undefined }); console.log(`labeled ${d.id} ${d.label}: truth [${d.truth.join(', ')}]`); }
    else if (cmd === 'export') { const ex = log.examples(); writeFileSync(a, ex.map(e => JSON.stringify(e)).join('\n') + '\n', { mode: 0o600 }); console.log(`wrote ${ex.length} labeled examples to ${a}`); }
    else { const c = log.counts(); console.log(`${c.n} decisions, ${c.labeled ?? 0} labeled (${c.wrong ?? 0} wrong).\nUsage: judge-data.mjs list | label <id> correct|wrong [--admit=0,2] | export <file.jsonl>`); }
  } finally { log.close(); }
}
