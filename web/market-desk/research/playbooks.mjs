// Playbooks: the steps and the answer shape for the common kinds of research question, kept as data and chosen per
// question, so the model follows a checklist instead of improvising over 120 tools (2026-11-08 review). One playbook
// is injected per turn as a short system message after the main prompt; the main prompt's bytes stay the same, so
// its prompt cache holds. Selection is deterministic (patterns over the question), with no model call.
//
// Each playbook: id, title, patterns (any match scores), steps (what to call, what not to), answer (its shape).

export const PLAYBOOKS = Object.freeze([
  {
    id: 'data_check', title: 'Is there enough data',
    patterns: [/\benough\b.*\b(data|history|observations|rows)\b/i, /\b(data|history)\b.*\benough\b/i, /\bdata (coverage|availability|check)\b/i, /\bcan (we|i) (research|test|study)\b/i, /\bis (the )?data (usable|thin|stale)\b/i],
    steps: [
      'Find the metric ids with list_data_catalog if you do not already know them, then call check_data for exactly those metrics (with the symbol when the source needs one).',
      'If any metric is thin, stale, unavailable or live_only, stop there: do not call optimize_research, score_custom_research_rule, run_research_sensitivity, any forest or threshold study, or any other test on that data.',
    ],
    answer: [
      'Lead with the verdict and its numbers: complete rows with matured outcomes against the policy minimum, and the newest row\'s age against its limit.',
      'Say what would make it usable (more recorded days, a live collector, a different window). Never present a result computed on thin data.',
    ],
  },
  {
    id: 'recall', title: 'What did we find or decide before',
    patterns: [/\b(last time|earlier|before|previously|the other day|last week|yesterday)\b/i, /\bwhat did (we|i|you)\b/i, /\bwe (found|decided|said|discussed|concluded|agreed)\b/i, /\b(remind me|recall)\b/i],
    steps: [
      'Call research_memory_threads to list saved conversations; pick the ones whose titles match the subject.',
      'Read the best match with research_memory_recover (and research_memory_read_message for long messages). Read before answering.',
      'Do not answer from general knowledge or from this conversation alone when the question is about an earlier one.',
    ],
    answer: [
      'Cite the earlier conversation by its title and say what it found or decided, in one or two sentences.',
      'If no saved conversation matches, say so plainly; never fill the gap with a guess.',
      'Memory is conversational context, not evidence: if the question needs current figures, say they may have changed and offer to re-check.',
    ],
  },
  {
    id: 'saved_rules', title: 'Saved rules and watches',
    patterns: [/\b(saved|my|frozen)\b.*\b(rules?|signals?|watch(es)?)\b/i, /\b(rules?|signals?|watch(es)?)\b.*\b(since|frozen|performed|done)\b/i],
    steps: [
      'Call research_market_pulse once: it covers every product.',
      'Only for a product the pulse shows with saved signals, call review_workspace_catalog for that product. Call list_polymarket_watches once.',
      'Do not call list_workspace_signals, review_shadow_rules or review_polymarket_rules for products the pulse shows as empty.',
    ],
    answer: [
      'Lead with how many active rules there are, each with its condition and current state.',
      'Name the products with nothing saved in one sentence. Give one caveat, not one per product.',
    ],
  },
  {
    id: 'venue_compare', title: 'BTC across Backpack and Hyperliquid',
    patterns: [/\b(backpack|hyperliquid)\b.*\b(compare|vs\.?|versus|difference|basis|spread|cheaper)\b/i, /\b(compare|vs\.?|versus)\b.*\b(backpack|hyperliquid)\b/i],
    steps: ['Call compare_venue_prices once; it reads both venues and Polymarket and saves the run with a receipt.'],
    answer: ['Lead with the difference in bps and which venue is lower; then the Backpack spread. The card shows the rest; do not re-list it.'],
  },
  {
    id: 'forecast', title: 'Daily crypto forecast',
    patterns: [/\bforecast\b/i, /\bbull(ish)?\b.*\bbear(ish)?\b/i, /\b(top|best) (longs|shorts)\b/i],
    steps: ['Call get_daily_crypto_forecast once.'],
    answer: ['Refer to the watchlist card; name at most three pairs per side if asked. Say it is a third-party opinion from the source, not a desk signal, and give the list day.'],
  },
  {
    id: 'polymarket_odds', title: 'Prediction market odds',
    patterns: [/\bpolymarket\b/i, /\bodds\b/i, /\bprediction markets?\b/i, /\bpricing (for|of|in)\b.*\b(fed|election|cut|hike|rate)\b/i],
    steps: [
      'Call search_polymarket once with a specific query.',
      'Call get_polymarket_book only for the single market the question is about, and only if a book, depth or liquidity is asked for.',
    ],
    answer: ['Quote the midpoint (or best bid/ask) as an indicative price, not a calibrated probability, and name the market and its resolution date.'],
  },
  {
    id: 'scenario', title: 'Scenario plan',
    patterns: [/\bscenario\b/i, /\bwhat if\b/i, /\bif (the )?(fed|cpi|election)\b/i],
    steps: [
      'Read the relevant prediction markets (search_polymarket) and the macro board (get_macro_board), once each.',
      'Call draft_scenario. When positions are asked for, give every branch a side, allocation, leverage, target, stop and a one-line rationale with its condition and invalidation.',
    ],
    answer: ['Summarise the plan in two or three sentences; the card shows the branches. Say it is hypothetical and places no orders.'],
  },
  {
    id: 'crypto_compare', title: 'Compare two crypto assets',
    patterns: [/\bcompare\b.*\b(btc|eth|sol|bnb|bitcoin|ether(eum)?|solana)\b.*\b(and|vs\.?|versus|with)\b.*\b(btc|eth|sol|bnb|bitcoin|ether(eum)?|solana)\b/i],
    steps: ['Call compare_crypto_assets once with both assets and the window asked for.'],
    answer: ['Lead with which finished ahead and by how much; then drawdown and volatility. Do not re-table the card.'],
  },
  {
    id: 'cards', title: 'Research cards and dashboards',
    patterns: [/\bdashboard\b/i, /\b(card|cards)\b/i, /\bundo (that|it)\b/i, /\b(show|put|plot|chart|graph)\b.*\b(in|as|on) (a |the |my )?(chart|graph|card|dashboard)\b/i, /\b(make|change|set) it\b.*\b((\d+|one|two|three|four|five|six|ten)\s*(years?|months?|weeks?|days?)|frozen|refresh)\b/i, /\b(remove|delete|move) (that|this|it|the)\b.*\b(card|chart)\b/i],
    steps: [
      'Pick the card source from create_card\'s closed list. If no listed source has the series asked for, do not substitute or invent one: say it is not available and name the nearest real source instead.',
      'For a new card call create_card once with a short title and the view asked for (the first allowed view otherwise). It reads the source first and saves nothing if the data is missing.',
      'For "that", "it" or "my X dashboard", use a card_id from this conversation, or call list_cards once to find it, then call update_card (dashboard to move, params or view to edit, remove, or undo).',
    ],
    answer: [
      'One or two sentences: what the card shows, its source, and where it lives (this conversation or which dashboard). The card shows its own figures and age; do not restate them.',
    ],
  },
  {
    id: 'thelma', title: 'THELMA data',
    patterns: [/\bthelma\b/i],
    steps: ['Call list_data_catalog and read THELMA\'s entry, including its pipeline state. Only then call research_workspace for THELMA if metrics are asked about.'],
    answer: ['Say what THELMA provides to the research chat today and how fresh it is (last good pipeline run). Do not describe data the tools did not return.'],
  },
]);

/** The best playbook for a question, or null. The highest number of matching patterns wins; ties go to list order. */
export function selectPlaybook(question) {
  const text = String(question || '');
  let best = null, bestScore = 0;
  for (const playbook of PLAYBOOKS) {
    const score = playbook.patterns.filter(p => p.test(text)).length;
    if (score > bestScore) { best = playbook; bestScore = score; }
  }
  return best;
}

/** The system message that carries a playbook into a turn. */
export function playbookMessage(playbook) {
  if (!playbook) return null;
  const list = items => items.map((item, i) => `${i + 1}. ${item}`).join('\n');
  return `Playbook for this question: ${playbook.title}. Follow it unless the question clearly needs something else; if you must stop early, say what you checked and what is left.\nSteps:\n${list(playbook.steps)}\nAnswer:\n${list(playbook.answer)}`;
}
