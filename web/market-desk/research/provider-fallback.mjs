// Host composition (moved from web/research/core on 2026-11-11): which providers exist and their fallback order.
// Provider fallback (2026-11-08): when the chosen model provider is out of quota, a research turn continues on the next
// signed-in provider instead of failing, and says so. A usage limit is remembered until the reset time the provider
// gave (or an hour), so later turns go straight to a provider that can answer. Only quota and rate-limit failures move
// a turn; any other error is the provider's answer and is reported as it is.
import { API_PROVIDERS, PROVIDER_INFO } from '../../research/models/providers.mjs';

export const PROVIDER_NAMES = Object.freeze({ codex: 'Codex', codex2: 'Codex (second account)', claude: 'Claude', 'grok-cli': 'Grok', anthropic: 'Claude API', openai: 'OpenAI-compatible', gpt: 'OpenAI API', grok: 'xAI API (Grok)', ollama: 'Ollama (local)' });
// What the page calls each route (owner, 2026-11-20): the reader never sees a provider's name, so the picker and the
// usage-limit notice use these. PROVIDER_NAMES stays for operator diagnostics that never reach the page.
export const ROUTE_LABELS = Object.freeze({ codex: 'Model A', claude: 'Model B', codex2: 'Model C', anthropic: 'Model D', openai: 'Model E', gpt: 'Model F', grok: 'Model G', 'grok-cli': 'Model H', ollama: 'Local model' });
// A local model has no quota to run out of, so it never hands a turn to a cloud provider by itself.
const FALLBACKS = Object.freeze({ codex: ['codex2', 'claude', 'anthropic'], codex2: ['codex', 'claude', 'anthropic'], claude: ['codex2', 'codex', 'anthropic'], anthropic: ['claude', 'codex', 'codex2'], openai: ['codex', 'codex2', 'claude'], gpt: ['codex', 'codex2', 'claude'], grok: ['codex', 'codex2', 'claude'], 'grok-cli': ['codex', 'codex2', 'claude'], ollama: [] });
// Billed per token on the person's own API key. A turn starts on one only when the person chose it; a quota error
// moves a turn onto one only where the host allows it (`meteredFallback`, off by default since 2026-11-18).
const METERED = new Set(API_PROVIDERS.filter(name => PROVIDER_INFO[name].kind === 'api'));
const LIMIT = /usage limit|rate limit|quota|too many requests|credit balance|out of credits/i;

export const isQuotaError = error => LIMIT.test(String(error?.message ?? error ?? ''));

/** The reset time a provider names ("try again at Nov 12th, 2026 3:36 PM"), or null. */
export function resetTime(message, now = Date.now()) {
  const match = /try again (?:at|after|on)\s+([A-Z][a-z]{2,8}\.? \d{1,2}(?:st|nd|rd|th)?,? \d{4}(?:,? \d{1,2}:\d{2}\s?(?:AM|PM)?)?)/i.exec(String(message ?? ''));
  if (!match) return null;
  const at = Date.parse(match[1].replace(/(\d)(st|nd|rd|th)/, '$1').replace(/,(?= \d{1,2}:)/, ''));
  return Number.isFinite(at) && at > now ? at : null;
}

export function createProviderRouter({ calls, available = () => true, meteredFallback = false, now = () => Date.now() }) {
  const limitedUntil = new Map();
  const usable = name => typeof calls[name] === 'function' && available(name) && !((limitedUntil.get(name) ?? 0) > now());
  const next = from => [from, ...(FALLBACKS[from] || []).filter(name => meteredFallback || !METERED.has(name))].find(usable) ?? null;

  /** A model call for one turn: starts on the chosen provider (or the next usable one) and moves on a quota error. */
  function forTurn(preferred, { onSwitch = () => {} } = {}) {
    let current = next(preferred) ?? preferred;
    if (current !== preferred) onSwitch({ from: preferred, to: current, until: limitedUntil.get(preferred) ?? null, reason: 'limited' });
    const call = async (input, options = {}) => {
      const tried = new Set();
      for (;;) {
        tried.add(current);
        try { return await calls[current](input, options); }
        catch (error) {
          if (!isQuotaError(error)) throw error;
          limitedUntil.set(current, resetTime(error.message, now()) ?? now() + 3_600_000);
          const to = next(current);
          if (!to || tried.has(to)) {
            const held = meteredFallback ? null : (FALLBACKS[current] || []).find(name => METERED.has(name) && usable(name) && !tried.has(name));
            if (!held) throw error;
            throw new Error(`${error.message} ${PROVIDER_NAMES[held]} is set up but bills per token, so it was not used; RESEARCH_METERED_FALLBACK=1 allows it after a limit.`, { cause: error });
          }
          options.onReset?.();
          onSwitch({ from: current, to, until: limitedUntil.get(current), reason: String(error.message).slice(0, 200) });
          current = to;
        }
      }
    };
    return { call, provider: () => current };
  }

  return { forTurn, limitedUntil: name => limitedUntil.get(name) ?? null };
}
