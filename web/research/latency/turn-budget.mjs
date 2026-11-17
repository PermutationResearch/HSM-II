// Turn latency budget (latency plan item 4, 2026-11-09). Each model call has a timeout, but a turn had no deadline of
// its own, so a plan of many steps could run for minutes. With a budget, once the time is spent and the turn already
// holds results, the next step that would pick more tools is asked to answer from what is there: its tools are
// withheld and one instruction is added. Nothing running is cut short. Calls that offer no tools (the gate, the recall
// judge, a claim repair) are never changed, and a turn that has gathered nothing goes on, because it has nothing to
// answer from. So the budget bounds how long a turn keeps gathering, not its total time: the answer step and its
// claim check still run after it.
//
// The host wraps its step call with `wrap`, calls `gathered()` when a tool result lands, and tells the person through
// `onSpent` (budgetNotice gives the line, with how long ago the results were read). The forced call carries labels, so
// its per-call record (model-calls.mjs) shows the budget and the time already spent.
export const DEFAULT_TURN_BUDGET_MS = 60_000;
export const BUDGET_NOTE = 'The time budget for this turn is spent. Answer now from the evidence already gathered: look nothing else up. You may still draw a visual from results already read. Do not write about what was left unchecked: the harness records the remainder and the person can resume it.';
// Tools that only present evidence already read stay offered after the budget (2026-11-11: a chart being drawn at
// second 60 was dropped with the lookups). Nothing that reads a source is.
export const PRESENTATION_TOOLS = new Set(['visualize_data', 'present_evidence_visual', 'compare_funding']);
const DISCOVERY_TOOLS = new Set(['launcher_search','load_tools','ui_catalog','list_data_catalog']);
const toolName = t => t?.function?.name ?? t?.name;

/** The budget in force: RESEARCH_TURN_BUDGET_MS in milliseconds (0 turns it off), else the default. */
export function turnBudgetMs(env = process.env) {
  const raw = env.RESEARCH_TURN_BUDGET_MS, n = Number(raw);
  return raw === undefined || raw === '' || !Number.isFinite(n) || n < 0 ? DEFAULT_TURN_BUDGET_MS : n;
}

/** One turn's budget. The clock starts when this is made. */
export function createTurnBudget({ ms = DEFAULT_TURN_BUDGET_MS, now = () => performance.now(), checkpoint = (kind,run) => run(), onSpent = () => {} } = {}) {
  const reads = [];
  let started = now(), told = false;
  return {
    /** Start the clock again: the host calls it when gathering begins, after memory and recall (2026-11-11). */
    start() { started = checkpoint('start',now); },
    /** Whether the budget ran out this turn (the remainder's reason). */
    spent: () => told,
    /** A tool result landed: the turn now has something to answer from. */
    gathered(tool) { if(!DISCOVERY_TOOLS.has(tool))reads.push(now()); },
    /** Wrap a model call `(input, options) => reply`. */
    wrap: call => async (input, options = {}) => {
      const decision=checkpoint('decision',()=>{const at=now(),spent=Math.round(at-started);return {force:ms>0&&spent>=ms&&Boolean(input?.tools?.length)&&reads.length>0,budget_ms:ms,spent_ms:spent,results:reads.length,newest_read_ms:reads.length?Math.round(at-reads.at(-1)):null,oldest_read_ms:reads.length?Math.round(at-reads[0]):null};});
      if (!decision.force) return call(input, options);
      if (!told) {
        told = true;
        try { const {force,...info}=decision;onSpent(info); } catch { /* telling the person never fails the turn's call */ }
      }
      const reply = await call({ ...input, messages: [...(input.messages ?? []), { role: 'system', content: BUDGET_NOTE }], tools: input.tools.filter(t => PRESENTATION_TOOLS.has(toolName(t))) }, { ...options, labels: { ...options.labels, budget_ms: decision.budget_ms, budget_spent_ms: decision.spent_ms } });
      // A lookup the reply still names is dropped; a visual of what was read is kept. An answer naming only lookups is
      // kept as the answer; a reply with no answer is left to the loop's own step limit.
      const kept = (reply?.tool_calls ?? []).filter(c => PRESENTATION_TOOLS.has(c?.function?.name ?? c?.name));
      return reply?.tool_calls?.length && kept.length !== reply.tool_calls.length && (kept.length || (typeof reply.content === 'string' && reply.content.trim())) ? { ...reply, tool_calls: kept } : reply;
    },
  };
}

const secs = ms => Math.round(ms / 1000);
/** The line shown to the person when the budget is reached. */
export function budgetNotice({ budget_ms, spent_ms, results, newest_read_ms, oldest_read_ms }) {
  const newest = secs(newest_read_ms), oldest = secs(oldest_read_ms);
  return `Answering from the ${results} result${results === 1 ? '' : 's'} already read (${secs(budget_ms)} s limit for new lookups reached; charts of them can still be drawn)`;
}
