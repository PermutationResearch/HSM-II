// What a workspace does without being asked (2026-11-18). A fresh install starts nothing that spends in the
// background and offers the chat nothing that runs the learning loop: until then the flow screener polled 250 pairs
// every bar, the dream pass called a model daily, a quota error could move a subscription turn to a metered API key,
// and the chat model could start the improver. Each is on only when its own variable is 1, or when
// RESEARCH_OWNER_DESK=1 (the owner's desk: everything as before) and its own variable is not 0.
const SWITCHES = Object.freeze({
  flowScreener: 'RESEARCH_FLOW_SCREENER',
  dream: 'RESEARCH_DREAM',
  warmKalshi: 'RESEARCH_WARM_KALSHI',
  learningTools: 'RESEARCH_LEARNING_TOOLS',
  meteredFallback: 'RESEARCH_METERED_FALLBACK',
});

export function deskDefaults(env = process.env) {
  const owner = env.RESEARCH_OWNER_DESK === '1';
  return Object.fromEntries(Object.entries(SWITCHES).map(([name, variable]) => [name, env[variable] === '1' || (owner && env[variable] !== '0')]));
}
