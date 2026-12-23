// One controlled context factor. Retrieval tools, transcript, reminders and budgets are unchanged.
export function episodeContextMode(value='automatic'){
 if(!['automatic','lookup'].includes(value))throw Error('RESEARCH_EPISODE_CONTEXT_MODE must be automatic or lookup');
 return value;
}
