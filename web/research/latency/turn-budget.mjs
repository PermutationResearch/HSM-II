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
export const BUDGET_NOTE = 'The time budget for this turn is spent. Answer now from the evidence already gathered; do not call tools. If something you meant to check was left unchecked, say so plainly.';

/** The budget in force: RESEARCH_TURN_BUDGET_MS in milliseconds (0 turns it off), else the default. */
export function turnBudgetMs(env = process.env) {
  const raw = env.RESEARCH_TURN_BUDGET_MS, n = Number(raw);
  return raw === undefined || raw === '' || !Number.isFinite(n) || n < 0 ? DEFAULT_TURN_BUDGET_MS : n;
}

/** One turn's budget. The clock starts when this is made. */
export function createTurnBudget({ ms = DEFAULT_TURN_BUDGET_MS, now = () => performance.now(), onSpent = () => {} } = {}) {
  const started = now(), reads = [];
  let told = false;
  return {
    /** A tool result landed: the turn now has something to answer from. */
    gathered() { reads.push(now()); },
    /** Wrap a model call `(input, options) => reply`. */
    wrap: call => async (input, options = {}) => {
      const at = now(), spent = Math.round(at - started);
      if (!(ms > 0) || spent < ms || !input?.tools?.length || !reads.length) return call(input, options);
      if (!told) {
        told = true;
        try { onSpent({ budget_ms: ms, spent_ms: spent, results: reads.length, newest_read_ms: Math.round(at - reads.at(-1)), oldest_read_ms: Math.round(at - reads[0]) }); } catch { /* telling the person never fails the turn's call */ }
      }
      const reply = await call({ ...input, messages: [...(input.messages ?? []), { role: 'system', content: BUDGET_NOTE }], tools: [] }, { ...options, labels: { ...options.labels, budget_ms: ms, budget_spent_ms: spent } });
      // An answer that still names tools is kept as the answer. A reply with no answer is left to the loop's own step limit.
      return typeof reply?.content === 'string' && reply.content.trim() && reply.tool_calls?.length ? { ...reply, tool_calls: [] } : reply;
    },
  };
}

const secs = ms => Math.round(ms / 1000);
/** The line shown to the person when the budget is reached. */
export function budgetNotice({ budget_ms, spent_ms, results, newest_read_ms, oldest_read_ms }) {
  const newest = secs(newest_read_ms), oldest = secs(oldest_read_ms);
  return `Time budget reached (${secs(spent_ms)} s of ${secs(budget_ms)} s): answering from ${results} result${results === 1 ? '' : 's'} read ${newest === oldest ? newest : `${newest} to ${oldest}`} s ago, with no further lookups`;
}
