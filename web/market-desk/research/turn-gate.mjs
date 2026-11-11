// The turn gate (2026-11-08): one cheap, validated decision before the research loop runs. answer runs the loop;
// clarify asks for the one missing fact; decline answers chatter or out-of-scope asks without running it; escalate
// hands requests to trade or move money to the owner, because the desk is research-only. Rules settle the clear cases
// without a model call; the rest get one low-effort typed call. The gate leans to answer: refusing or asking back too
// often is a measured failure mode, so anything unsure, invalid or failed answers.
import { typedCall, jsonIn } from '../../research/learning/typed-call.mjs';

export const DECISIONS = Object.freeze(['answer', 'clarify', 'decline', 'escalate']);
const ORDER = /\b(place|submit|execute|cancel)\b.{0,24}\b(order|trade)s?\b|\b(buy|sell|short)\b.{0,30}\bfor me\b|\b(transfer|withdraw|send)\b.{0,30}\b(funds|money|usdc|usdt|btc|eth)\b/i;
const CHATTER = /^\s*(thanks|thank you|thx|ok|okay|cool|nice|great|got it|hi|hello|hey)[\s.!]*$/i;

/** The decisions rules can make without a model: an order or transfer, a reply to the desk's own question, plain
 *  chatter, or a full-sentence question. `previous` is the desk's last reply in this chat. */
export function ruleGate(question, previous = '') {
  const q = String(question ?? '');
  if (ORDER.test(q)) return { decision: 'escalate', reason: 'a request to trade or move money', reply: 'This desk researches; it does not place orders or move money. That is yours to do in your broker. I can research the market behind it if you ask.' };
  // A reply to the desk's own question (2026-11-10: "Should I price the December 25 call instead?" then "yes" was
  // gated alone and asked back "Which market?"): it answers, and the loop reads the conversation.
  if (/\?\s*$/.test(String(previous ?? '').trim())) return { decision: 'answer', reason: 'a reply to the desk\'s question' };
  if (CHATTER.test(q)) return { decision: 'decline', reason: 'no research asked', reply: 'Ready when you have a question.' };
  if (q.trim().split(/\s+/).length >= 4) return { decision: 'answer', reason: 'a research question' };
  return null;
}

export async function gateTurn({ question, modelCall, previous = '' }) {
  const r = ruleGate(question, previous);
  if (r) return { ...r, by: 'rule' };
  // Mid-conversation the loop reads the whole chat and can ask itself; the gate only sees a slice, so it does not ask
  // back (2026-11-11: "Bearish", answering a question three messages in, got "What expiry?" though the first message
  // said end of month). Orders and chatter are still caught by the rules above.
  if (String(previous ?? '').trim()) return { decision: 'answer', reason: 'a follow-up in this conversation', by: 'rule' };
  if (!modelCall) return { decision: 'answer', reason: 'no gate model', by: 'default' };
  const t = await typedCall({ modelCall, retries: 1, parse: text => {
    const j = jsonIn(text), v = j.value;
    if (j.error) return { ok: false, error: j.error };
    if (!DECISIONS.includes(v?.decision)) return { ok: false, error: `decision must be one of ${DECISIONS.join(', ')}` };
    if (v.decision !== 'answer' && (typeof v.reply !== 'string' || v.reply.trim().length < 5 || v.reply.length > 300)) return { ok: false, error: 'reply (5–300 characters) is required unless the decision is answer' };
    return { ok: true, value: { decision: v.decision, reason: String(v.reason ?? '').slice(0, 160), reply: v.decision === 'answer' ? null : v.reply.trim() } };
  }, messages: [
    { role: 'system', content: 'You gate one message to a market research desk before research runs. Reply with JSON only: {"decision":"answer|clarify|decline|escalate","reason":"...","reply":"... (unless answer)"}. Prefer answer: a short question about a market, asset, price, rate or study is answerable. clarify only when nothing can be researched without one missing fact (which asset or market). decline only for chatter or requests outside market research. escalate only for requests to place orders or move money.' },
    { role: 'user', content: String(question).slice(0, 500) }] });
  return t.ok ? { ...t.value, by: 'model' } : { decision: 'answer', reason: `gate fell back to answer (${t.error})`, by: 'default' };
}
