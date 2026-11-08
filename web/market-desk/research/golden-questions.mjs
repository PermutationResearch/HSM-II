// Golden questions (2026-11-08 review): a few real questions whose correct tool path and answer shape are known, run
// against a live research workspace to catch regressions that unit tests with a fake model cannot (the model choosing
// tools, following a playbook, answering with the numbers). Each case is graded only from the streamed /ask events.
//
//   node research/golden-questions.mjs <workspace-url> [--provider codex|claude] [--only <id>]
//
// The workspace URL is the tokenised one the server prints at start ("Research workspace: http://127.0.0.1:…/<token>/").
// Each run starts a new conversation, so it adds threads to that workspace's chat history; point it at a check home.

export const GOLDEN_QUESTIONS = Object.freeze([
  {
    id: 'thin_data',
    question: 'Is there enough NVDA stock-token data to research the pool vs quote gap?',
    playbook: 'data_check',
    mustCall: ['check_data'],
    mustNotCall: ['optimize_research', 'score_custom_research_rule', 'run_research_sensitivity'],
    // The verdict comes with its numbers: a count of rows/observations and the policy minimum it is measured against.
    answer: [
      { why: 'names the rows, observations or samples it counted', test: a => /\b(rows?|observations?|samples?)\b/i.test(a) },
      { why: 'gives at least two numbers (what was found and the minimum)', test: a => (a.match(/\b\d[\d,.]*\b/g) || []).length >= 2 },
      { why: 'states a verdict (enough / not enough / thin / usable)', test: a => /\b(not enough|enough|insufficient|thin|usable|unusable|sufficient)\b/i.test(a) },
    ],
  },
  {
    id: 'cross_thread_recall',
    question: 'What did we find earlier about NVDA pool gap data?',
    playbook: 'recall',
    mustCall: ['research_memory_threads'],
    mustNotCall: [],
    // Either it cites an earlier conversation by its saved title, or it says plainly that none matches.
    answer: [
      {
        why: 'cites a saved conversation title or says none matches',
        test: (a, ctx) => ctx.threadTitles.some(t => t.length >= 12 && a.toLowerCase().includes(t.toLowerCase().slice(0, 24))) ||
          /\b(no|none of the|couldn['’]t find|could not find|did not find|didn['’]t find)\b[^.]{0,60}\b(saved|earlier|previous|prior)?\s*(conversations?|threads?|chats?)\b/i.test(a),
      },
    ],
  },
]);

/** Grade one case from its streamed events. Pure, so it can be unit-tested with recorded or fake events. */
export function gradeGolden(golden, events) {
  const called = events.filter(e => e.type === 'tool_progress' && e.status === 'running' && typeof e.tool === 'string').map(e => e.tool);
  const answerEvent = [...events].reverse().find(e => e.type === 'answer');
  const answer = String(answerEvent?.text || '');
  const playbook = events.find(e => e.type === 'playbook')?.id ?? null;
  const threadEvidence = events.find(e => e.type === 'evidence' && e.name === 'research_memory_threads');
  const threadTitles = (threadEvidence?.data?.threads || []).map(t => String(t.title || '')).filter(Boolean);
  const failures = [];
  if (golden.playbook && playbook !== golden.playbook) failures.push(`playbook ${playbook ?? 'none'}, expected ${golden.playbook}`);
  for (const tool of golden.mustCall) if (!called.includes(tool)) failures.push(`did not call ${tool}`);
  for (const tool of golden.mustNotCall) if (called.includes(tool)) failures.push(`called ${tool}, which this question must not run`);
  if (!answer.trim()) failures.push('no answer');
  else for (const check of golden.answer) if (!check.test(answer, { threadTitles })) failures.push(`answer: ${check.why}`);
  const error = events.find(e => e.type === 'error');
  if (error) failures.push(`stream error: ${String(error.text || '').slice(0, 160)}`);
  return { id: golden.id, pass: failures.length === 0, failures, called, playbook, answer };
}

/** Ask one question on a live workspace and collect its NDJSON events. */
export async function askWorkspace(workspaceUrl, question, { provider = 'codex', fetchImpl = fetch, timeoutMs = 300_000, threadId = crypto.randomUUID() } = {}) {
  const base = new URL(workspaceUrl);
  const root = base.pathname.replace(/\/$/, '');
  const response = await fetchImpl(new URL(`${root}/ask`, base.origin), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Origin: base.origin },
    body: JSON.stringify({ question, history: [], thread_id: threadId, provider }),
    signal: AbortSignal.timeout(timeoutMs),
  });
  if (!response.ok) throw new Error(`ask returned HTTP ${response.status}`);
  const events = [];
  let buffer = '';
  const decoder = new TextDecoder();
  for await (const chunk of response.body) {
    buffer += decoder.decode(chunk, { stream: true });
    let newline;
    while ((newline = buffer.indexOf('\n')) >= 0) {
      const line = buffer.slice(0, newline).trim();
      buffer = buffer.slice(newline + 1);
      if (line) events.push(JSON.parse(line));
    }
  }
  if (buffer.trim()) events.push(JSON.parse(buffer));
  return events;
}

async function main(argv) {
  const url = argv.find(a => /^https?:\/\//.test(a));
  if (!url) throw new Error('usage: node research/golden-questions.mjs <workspace-url> [--provider codex|claude] [--only <id>]');
  const flag = name => { const i = argv.indexOf(name); return i >= 0 ? argv[i + 1] : undefined; };
  const provider = flag('--provider') || 'codex', only = flag('--only');
  const cases = GOLDEN_QUESTIONS.filter(g => !only || g.id === only);
  if (!cases.length) throw new Error(`no golden question with id ${only}`);
  const results = [];
  for (const golden of cases) {
    const started = Date.now();
    let result;
    try { result = gradeGolden(golden, await askWorkspace(url, golden.question, { provider })); }
    catch (error) { result = { id: golden.id, pass: false, failures: [`run failed: ${error.message}`], called: [], playbook: null, answer: '' }; }
    result.seconds = Math.round((Date.now() - started) / 100) / 10;
    results.push(result);
    console.log(`${result.pass ? 'PASS' : 'FAIL'} ${golden.id} (${result.seconds} s) playbook=${result.playbook ?? 'none'} tools=${result.called.join(',') || 'none'}`);
    for (const failure of result.failures) console.log(`  - ${failure}`);
    console.log(`  answer: ${result.answer.replace(/\s+/g, ' ').slice(0, 400)}`);
  }
  process.exitCode = results.every(r => r.pass) ? 0 : 1;
}

if (import.meta.url === `file://${process.argv[1]}`) main(process.argv.slice(2)).catch(error => { console.error(error.message); process.exitCode = 2; });
