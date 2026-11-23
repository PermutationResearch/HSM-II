// Reporting the loop honestly (2026-11-08, survey §8 into brief §9). Improvement is a trajectory under a fixed budget,
// not a peak score: each report runs the held-out third of the golden suite (cases the loop's gate never sees, split
// by a hash of their id) under the policy in force, with a reporting model configuration distinct from the one that
// drives promotion, and is kept per policy version. Regressions on cases an earlier report solved are listed, not
// averaged away, and human input is counted as loop cost: rollbacks, owner versions, critic acknowledgments, judge
// labels, answer feedback. State lives in <home>/policy-reports.sqlite.
import { createHash } from 'node:crypto';
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

/** Gate or held-out, fixed by the case id: about a third of the suite is held out from the loop. */
export const splitOf = id => (createHash('sha256').update(String(id)).digest()[0] % 3 === 0 ? 'heldout' : 'gate');

export function createReports({ home, store, critic, judgeLog = null, feedback = null, now = () => Date.now() }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'policy-reports.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS policy_reports (id TEXT PRIMARY KEY, at INTEGER NOT NULL, versions TEXT NOT NULL, reporter TEXT NOT NULL, critic_sha TEXT, cases INTEGER NOT NULL, correct INTEGER NOT NULL, rows TEXT NOT NULL, errors INTEGER NOT NULL)`);
  const sec = () => Math.floor(now() / 1000), parse = r => ({ ...r, versions: JSON.parse(r.versions), rows: JSON.parse(r.rows) });

  /** Route the held-out cases under the policy in force with the reporting configuration; failed routes are counted apart. */
  async function run({ cases, routeCase, reporter, signal }) {
    const held = cases.filter(k => splitOf(k.id) === 'heldout'), policy = store.active(), rows = [];
    for (const k of held) { signal?.throwIfAborted(); const r = await routeCase(k.question, policy); rows.push({ id: k.id, tool: r.tool ?? null, ok: k.tools.includes(r.tool), error: r.error ? String(r.error).slice(0, 160) : null }); }
    const id = randomUUID(), errors = rows.filter(r => r.error).length;
    db.prepare('INSERT INTO policy_reports (id, at, versions, reporter, critic_sha, cases, correct, rows, errors) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)')
      .run(id, sec(), JSON.stringify(policy.versions), String(reporter), critic?.check().sha256 ?? null, rows.length, rows.filter(r => r.ok).length, JSON.stringify(rows), errors);
    return parse(db.prepare('SELECT * FROM policy_reports WHERE id=?').get(id));
  }

  /** Human input spent on the loop, so "self"-improvement is reported with its supervision. */
  function interventions() {
    const versions = store.history({ limit: 10000 });
    return { rollbacks: versions.filter(v => v.origin === 'owner' && /^rollback/.test(v.rationale ?? '')).length, owner_versions: versions.filter(v => v.origin === 'owner' && !/^rollback/.test(v.rationale ?? '')).length,
      critic_acknowledgments: critic?.audit().length ?? 0, critic_corrections: (critic?.audit() ?? []).reduce((n, e) => n + (e.corrections?.length ?? 0), 0), judge_labels: judgeLog?.counts().labeled ?? 0, answer_feedback: feedback?.counts().total ?? 0 };
  }

  /** The trajectory: each report with its policy versions, and the held-out cases an earlier clean report solved that a later one lost. */
  function trajectory({ limit = 30 } = {}) {
    const reports = db.prepare('SELECT * FROM policy_reports ORDER BY at ASC').all().map(parse).slice(-limit), solved = new Map(), regressions = [];
    for (const r of reports) {
      for (const row of r.rows) {
        if (row.error) continue;
        if (row.ok) solved.set(row.id, r.at);
        else if (solved.has(row.id)) regressions.push({ case: row.id, solved_at: solved.get(row.id), lost_at: r.at, versions: r.versions, chose: row.tool });
      }
    }
    return { kind: 'policy_report', held_out_cases: reports.at(-1)?.cases ?? null,
      reports: reports.map(r => ({ at: r.at, versions: r.versions, reporter: r.reporter, correct: r.correct, cases: r.cases, failed_routes: r.errors, accuracy: r.cases - r.errors ? Math.round(r.correct / (r.cases - r.errors) * 1000) / 1000 : null })),
      regressions, interventions: interventions(),
      note: 'Held-out cases are never used by the gate. Reports use a different model configuration from promotion. A report with failed routes measures the provider, not the policy; its accuracy counts only routes that ran.' };
  }
  return { run, trajectory, interventions, close: () => db.close() };
}
