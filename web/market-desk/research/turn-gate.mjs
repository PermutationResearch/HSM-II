// The turn gate (2026-11-08): one cheap, validated decision before the research loop runs. answer runs the loop;
// clarify asks for the one missing fact; decline answers chatter or out-of-scope asks without running it; escalate
// hands requests to trade or move money to the owner, because the desk is research-only. Rules settle the clear cases
// without a model call; the rest get one low-effort typed call. The gate leans to answer: refusing or asking back too
// often is a measured failure mode, so anything unsure, invalid or failed answers.

export const DECISIONS = Object.freeze(['answer', 'clarify', 'decline', 'escalate']);
const ORDER = /\b(place|submit|execute|cancel)\b.{0,24}\b(order|trade)s?\b|\b(buy|sell|short)\b.{0,30}\bfor me\b|\b(transfer|withdraw|send)\b.{0,30}\b(funds|money|usdc|usdt|btc|eth)\b/i;
// A question about orders or transfers is research ("How do I execute a basis trade?", "Which wallets send the most
// USDC?", 2026-11-11); one aimed at the person's own money ("can you buy BTC for me?") is still an order.
const QUESTION = /^\s*(how|which|what|why|when|where|who|show|list|is|are|does|do|did|can|could|should|would|explain|compare|chart)\b/i;
const MINE = /\bfor me\b|\bmy (funds|money|account|wallet|usdc|usdt|btc|eth|position)s?\b/i;
const CHATTER = /^\s*(thanks|thank you|thx|ok|okay|cool|nice|great|got it|hi|hello|hey)[\s.!]*$/i;

/** The decisions rules can make without a model: an order or transfer, a reply to the desk's own question, plain
 *  chatter, or a full-sentence question. `previous` is the desk's last reply in this chat. */
export function ruleGate(question, previous = '') {
  const q = String(question ?? '');
  // A research request can explicitly rule out execution; keep separate positive actions visible.
  const requestedActions=q.replace(/\b(?:do\s+not|don['’]t|never)\s+(?:place|submit|execute|cancel)\b/gi,'');
  if (ORDER.test(requestedActions) && (!QUESTION.test(q) || MINE.test(q))) return { decision: 'escalate', reason: 'a request to trade or move money', reply: 'This desk researches; it does not place orders or move money. That is yours to do in your broker. I can research the market behind it if you ask.' };
  // A reply to the desk's own question (2026-11-10: "Should I price the December 25 call instead?" then "yes" was
  // gated alone and asked back "Which market?"): it answers, and the loop reads the conversation.
  if (/\?\s*$/.test(String(previous ?? '').trim())) return { decision: 'answer', reason: 'a reply to the desk\'s question' };
  if (CHATTER.test(q)) return { decision: 'decline', reason: 'no research asked', reply: 'Ready when you have a question.' };
  if (q.trim().split(/\s+/).length >= 4) return { decision: 'answer', reason: 'a research question' };
  return null;
}

// Rules only (owner, 2026-11-11): no lab classifies the standalone turn before the model sees history, and a gate that
// asked back lost context ("Bearish" got "What expiry?"). Orders and chatter are still caught here; clarifying is the
// loop's own call, with the whole thread visible (follow-up.mjs).
export async function gateTurn({ question, previous = '' }) {
  return { ...(ruleGate(question, previous) ?? { decision: 'answer', reason: 'a research question' }), by: 'rule' };
}
