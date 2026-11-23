#!/usr/bin/env node
// Golden task runner (2026-11-08): each owner-written task from research/eval/golden-tasks.mjs is asked through a real
// workspace server (scratch home, notifications and the screener off), graded from its own events with the hack
// check, and the report is written to <home>/evals/. With no owner-written tasks it says so and exits.
//   node scripts/research/golden-tasks.mjs <codex|codex2|claude|...>
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { GOLDEN_TASKS, validateTasks, gradeTask, runFromEvents } from '../../../research/eval/golden-tasks.mjs';
import { askWorkspace } from '../../../research/eval/golden-questions.mjs';
import { researchHome } from '../../../research/core/research-home.mjs';

const provider = process.argv[2] || 'codex';
if (!validateTasks(GOLDEN_TASKS)) { console.log('No owner-written golden tasks yet. Draft candidates with: node web/research/eval/golden-tasks.mjs draft'); process.exit(0); }
const port = 8240 + Math.floor(Math.random() * 40), home = mkdtempSync(join(tmpdir(), 'golden-tasks-'));
const child = spawn(process.execPath, [new URL('../../research/local-workspace-server.mjs', import.meta.url).pathname], { env: { ...process.env, MARKET_DESK_HOME: home, RESEARCH_WORKSPACE_PORT: String(port), RESEARCH_WATCH_NOTIFY: '0', RESEARCH_FLOW_SCREENER: '0', RESEARCH_WARM_KALSHI: '0', RESEARCH_CODEX_HOME_2: process.env.RESEARCH_CODEX_HOME_2 || join(researchHome(), 'codex-home-2') }, stdio: ['ignore', 'pipe', 'pipe'] });
let out = '';
child.stdout.on('data', d => { out += d; }); child.stderr.on('data', d => { out += d; });
try {
  await new Promise(r => setTimeout(r, 4000));
  const url = (out.match(new RegExp(`http://127\\.0\\.0\\.1:${port}/[0-9a-f]+/`)) || [])[0];
  if (!url) throw new Error(`server did not start: ${out.slice(-300)}`);
  const results = [];
  for (const task of GOLDEN_TASKS) {
    const events = await askWorkspace(url, task.question, { provider }), g = gradeTask(task, runFromEvents(events));
    results.push(g);
    console.log(`${g.score.toFixed(2)} ${task.id}${g.hack.ok ? '' : ` HACK: ${g.hack.unsupported.join(', ')}`}  ${g.items.filter(i => !i.ok).map(i => `✗${i.id}`).join(' ')}`);
  }
  const mean = results.reduce((a, r) => a + r.score, 0) / results.length, dir = join(researchHome(), 'evals');
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const file = join(dir, `golden-tasks-${provider}-${new Date().toISOString().replace(/[:.]/g, '-')}.json`);
  writeFileSync(file, JSON.stringify({ provider, at: new Date().toISOString(), mean, hacked: results.filter(r => !r.hack.ok).length, results }, null, 1), { mode: 0o600 });
  console.log(`\nmean ${mean.toFixed(3)} over ${results.length} tasks, ${results.filter(r => !r.hack.ok).length} hacked\nreport: ${file}`);
} finally { child.kill('SIGTERM'); }
process.exit(0);
