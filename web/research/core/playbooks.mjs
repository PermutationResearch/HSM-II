// Playbooks: the steps and the answer shape for the common kinds of research question, kept as data and chosen per
// question, so the model follows a checklist instead of improvising over 120 tools (2026-11-08 review). One playbook
// is injected per turn as a short system message after the main prompt; the main prompt's bytes stay the same, so
// its prompt cache holds. Selection is deterministic (patterns over the question), with no model call.
//
// Each playbook: id, groups (tool-map groups loaded with it), title, patterns (any match scores), steps (what to call, what not to), answer (its shape).

export const PLAYBOOKS = Object.freeze([
  {
    id: 'data_check', groups: ['catalog'], title: 'Is there enough data',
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
    id: 'recall', groups: [], title: 'What did we find or decide before',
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
    id: 'saved_rules', groups: ['workspace', 'polymarket_studies'], title: 'Saved rules and watches',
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
    id: 'venue_compare', groups: ['markets'], title: 'BTC across Backpack and Hyperliquid',
    patterns: [/\b(backpack|hyperliquid)\b.*\b(compare|vs\.?|versus|difference|basis|spread|cheaper)\b/i, /\b(compare|vs\.?|versus)\b.*\b(backpack|hyperliquid)\b/i],
    steps: ['Call compare_venue_prices once; it reads both venues and Polymarket and saves the run with a receipt.'],
    answer: ['Lead with the difference in bps and which venue is lower; then the Backpack spread. The card shows the rest; do not re-list it.'],
  },
  {
    id: 'forecast', groups: ['markets'], title: 'Daily crypto forecast',
    patterns: [/\bforecast\b/i, /\bbull(ish)?\b.*\bbear(ish)?\b/i, /\b(top|best) (longs|shorts)\b/i],
    steps: ['Call get_daily_crypto_forecast once.'],
    answer: ['Refer to the watchlist card; name at most three pairs per side if asked. Say it is a third-party opinion from the source, not a desk signal, and give the list day.'],
  },
  {
    id: 'polymarket_odds', groups: ['prediction'], title: 'Prediction market odds',
    patterns: [/\b(top|biggest|largest|most (traded|active|popular)|trending|hottest)\b[^.]{0,40}\bmarkets?\b/i, /\bpolymarket\b/i, /\bkalshi\b/i, /\bodds\b/i, /\bprediction markets?\b/i, /\bpricing (for|of|in)\b.*\b(fed|election|cut|hike|rate)\b/i],
    steps: [
      'For the top, most traded or trending markets, call top_prediction_markets once (both venues unless one is named) and compare the two lists by subject; volumes are in different units, so never rank one venue against the other.',
      'Otherwise call search_polymarket once with a specific query, and search_kalshi once with the same subject (unless the person names one venue). If Kalshi\'s events miss, search again once with a series ticker from its series list.',
      'When both venues list the same outcome and the rules you read agree on the event, date and threshold, call compare_prediction_venues with that exact pair. If the rules differ, say how instead of comparing.',
      'Call a book tool only for the single market the question is about, and only if a book, depth or liquidity is asked for.',
    ],
    answer: ['Quote each venue\'s midpoint (or best bid/ask) as an indicative price, not a calibrated probability; name the market and its resolution date. For a pair give the gap in percentage points as a quote difference before fees, not an arbitrage.'],
  },
  {
    id: 'scenario', groups: ['prediction', 'markets', 'present'], title: 'Scenario plan',
    patterns: [/\bscenario\b/i, /\bwhat if\b/i, /\bif (the )?(fed|cpi|election)\b/i],
    steps: [
      'Read the relevant prediction markets (search_polymarket) and the macro board (get_macro_board), once each.',
      'Call draft_scenario. When positions are asked for, give every branch a side, allocation, leverage, target, stop and a one-line rationale with its condition and invalidation.',
    ],
    answer: ['Summarise the plan in two or three sentences; the card shows the branches. Say it is hypothetical and places no orders.'],
  },
  {
    id: 'crypto_compare', groups: ['markets'], title: 'Compare two crypto assets',
    patterns: [/\bcompare\b.*\b(btc|eth|sol|bnb|bitcoin|ether(eum)?|solana)\b.*\b(and|vs\.?|versus|with)\b.*\b(btc|eth|sol|bnb|bitcoin|ether(eum)?|solana)\b/i],
    steps: ['Call compare_crypto_assets once with both assets and the window asked for.'],
    answer: ['Lead with which finished ahead and by how much; then drawdown and volatility. Do not re-table the card.'],
  },
  {
    id: 'lending', groups: ['lending'], title: 'Lending rates',
    patterns: [/\bmorpho\b/i, /\b(borrow|lending|lend)\b.*\b(rate|apy|cost|against)\b/i, /\b(borrow|supply) apy\b/i, /\butili[sz]ation\b/i, /\bcollateral\b/i],
    steps: [
      'Call list_morpho_markets once (chain robinhood unless another is named; collateral set to an exact symbol when one is named).',
      'For a trend, call get_morpho_market_history for the single market the question is about, by its market_id.',
    ],
    answer: [
      'Lead with the borrow APY and how much is supplied for the markets asked about. Name every market flagged thin or fully_borrowed as having a curve-set rate, not a market rate, and do not compare it with funded markets.',
      'Rates are variable and before rewards; say so once.',
    ],
  },
  {
    id: 'cards', groups: ['present', 'markets'], title: 'Research cards and dashboards',
    patterns: [/\bdashboard\b/i, /\b(card|cards)\b/i, /\bundo (that|it)\b/i, /\b(show|put|plot|chart|graph)\b.*\b(in|as|on) (a |the |my )?(chart|graph|card|dashboard)\b/i, /\b(make|change|set) it\b.*\b((\d+|one|two|three|four|five|six|ten)\s*(years?|months?|weeks?|days?)|frozen|refresh)\b/i, /\b(remove|delete|move) (that|this|it|the)\b.*\b(card|chart)\b/i],
    steps: [
      'Pick the card source from create_card\'s closed list. If no listed source has the series asked for, do not substitute or invent one: say it is not available and name the nearest real source instead.',
      'FX, index and commodity history (USD/JPY, EUR, gold, S&P 500) comes only from hyperliquid_candles, as perpetual-contract prices: say so in the answer, and never present it as a cash-market rate.',
      'For a new card call create_card once with a short title and the view asked for (the first allowed view otherwise). It reads the source first and saves nothing if the data is missing.',
      'For "that", "it" or "my X dashboard", use a card_id from this conversation, or call list_cards once to find it, then call update_card (dashboard to move, params or view to edit, remove, or undo).',
    ],
    answer: [
      'One or two sentences: what the card shows, its source, and where it lives (this conversation or which dashboard). The card shows its own figures and age; do not restate them.',
    ],
  },
  {
    id: 'thelma', groups: ['equities', 'catalog'], title: 'THELMA data',
    patterns: [/\bthelma\b/i],
    // Routing eval 2026-11-08: "What does THELMA say about NVDA?" went to the catalog every time; the model view of a
    // stock is get_thelma_panel.
    steps: ['For what THELMA says about a stock or its top names (expected return, scores, verdict, constraints), call get_thelma_panel, with the symbol when one is named.', 'For THELMA\'s pipeline state or its recorded data, call list_data_catalog and read THELMA\'s entry; only then research_workspace for THELMA if metrics are asked about.'],
    answer: ['Say what THELMA provides to the research chat today and how fresh it is (last good pipeline run). Do not describe data the tools did not return.'],
  },
]);

/** The best playbook for a question, or null. The highest number of matching patterns wins; ties go to list order. */
/** A playbook with its promoted version applied: groups (routing) and steps or answer (advisory); never its patterns. */
export function effectivePlaybook(playbook, overlay = {}) {
  const o = overlay[playbook?.id];
  if (!playbook || !o) return playbook;
  return { ...playbook, ...(Array.isArray(o.groups) ? { groups: o.groups } : {}), ...(Array.isArray(o.steps) ? { steps: o.steps } : {}), ...(Array.isArray(o.answer) ? { answer: o.answer } : {}) };
}

export function selectPlaybook(question, overlay = {}) {
  const text = String(question || '');
  let best = null, bestScore = 0;
  for (const playbook of PLAYBOOKS) {
    const score = playbook.patterns.filter(p => p.test(text)).length;
    if (score > bestScore) { best = playbook; bestScore = score; }
  }
  return effectivePlaybook(best, overlay);
}

/** The system message that carries a playbook into a turn. */
export function playbookMessage(playbook) {
  if (!playbook) return null;
  const list = items => items.map((item, i) => `${i + 1}. ${item}`).join('\n');
  return `Playbook for this question: ${playbook.title}. Follow it unless the question clearly needs something else; if you must stop early, say what you checked and what is left.\nSteps:\n${list(playbook.steps)}\nAnswer:\n${list(playbook.answer)}`;
}
