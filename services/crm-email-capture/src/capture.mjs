// Turn a mailbox into suggested CRM deals.
//
// Messages are grouped by the outside party (the prospect's address), replayed
// oldest first through the rules, and folded into one capture record per
// party. A capture record is the machine's current view of that prospect; it
// is written under `source_system = "email-capture"` and is never the
// confirmed deal. People confirm, edit, or dismiss it in the Company OS CRM,
// which writes its own `source_system = "crm"` record.

import {
  CAPTURE_STAGES,
  STAGE_LABELS,
  classifyMessage,
  extractAccountName,
  extractMonthlyFeeCents,
  extractUnits,
  stageRank,
} from "./rules.mjs";

export const CAPTURE_SOURCE_SYSTEM = "email-capture";
export const CAPTURE_SCHEMA = "hsm.crm.email_capture.v1";
/** Bump when rules change so re-captured payloads get a higher source_version. */
export const RULESET_REVISION = 1;

const MAX_EVENTS = 30;
const MAX_EVIDENCE = 20;
const AUTOMATED_SENDER = /(^|[._-])(no-?reply|do-?not-?reply|notifications?|mailer-daemon|postmaster|bounce)([._-]|@)/i;

export function normalizeAddress(address) {
  return String(address ?? "").trim().toLowerCase();
}

/** The outside party for a message, or null when there is none worth tracking. */
export function partyFor(message, ownAddresses) {
  const own = new Set(ownAddresses.map(normalizeAddress));
  const candidates = message.direction === "inbound" ? [message.fromAddress] : message.toAddresses;
  for (const candidate of candidates) {
    const address = normalizeAddress(candidate);
    if (!address.includes("@") || own.has(address) || AUTOMATED_SENDER.test(address)) continue;
    return address;
  }
  return null;
}

// Payloads must be a pure function of the messages: the same source_version
// with a different payload is a 409 at Company OS. Time-based hints ("N days
// without a reply") are computed by the reader from `capture.last_at`.
function nextAction(state) {
  const name = state.name ?? state.personName ?? state.address;
  if (state.lastDirection === "inbound") return `Reply to ${name}`;
  switch (state.stage) {
    case "lead":
    case "in_discussion":
      return "Send a proposal";
    case "proposal_sent":
      return "Follow up on the proposal if there is no reply";
    case "contract_sent":
      return "Get the signed contract back";
    case "contract_returned":
      return "Check the returned contract and mark the deal won";
    default:
      return "Review";
  }
}

/**
 * @param {import("./rules.mjs").CaptureMessage[]} messages
 * @param {{ ownAddresses: string[], currency?: string }} options
 */
export function captureDeals(messages, options) {
  const currency = options.currency ?? "CAD";
  const ordered = [...messages].sort((a, b) => Date.parse(a.receivedAt) - Date.parse(b.receivedAt));
  /** @type {Map<string, any>} */
  const parties = new Map();

  for (const message of ordered) {
    const address = partyFor(message, options.ownAddresses);
    if (!address) continue;
    const state = parties.get(address);
    const event = classifyMessage(message, { stage: state?.stage ?? null });
    if (!event) continue;

    const at = Date.parse(message.receivedAt);
    const next = state ?? {
      address,
      name: null,
      personName: null,
      stage: null,
      units: null,
      monthlyFeeCents: null,
      firstMs: at,
      lastMs: at,
      lastDirection: message.direction,
      events: [],
      evidence: [],
    };
    if (event.stage && (next.stage === null || stageRank(event.stage) > stageRank(next.stage))) next.stage = event.stage;
    // A syndicate or building name beats a person's name, whenever it first appears.
    next.name ??= extractAccountName(message.subject, message.preview);
    if (message.direction === "inbound" && message.fromName.trim()) next.personName ??= message.fromName.trim();
    next.units ??= extractUnits(`${message.subject}\n${message.preview}`);
    if (event.event === "proposal_sent") next.monthlyFeeCents = extractMonthlyFeeCents(message.preview) ?? next.monthlyFeeCents;
    next.lastMs = Math.max(next.lastMs, at);
    next.lastDirection = message.direction;
    if (message.direction === "outbound") next.lastOutboundAt = message.receivedAt;
    next.events.push({
      message_id: message.id,
      at: message.receivedAt,
      direction: message.direction,
      event: event.event,
      stage: event.stage,
      reason: event.reason,
      subject: message.subject.slice(0, 200),
    });
    next.evidence.push({
      message_id: message.id,
      internet_message_id: message.internetMessageId,
      conversation_id: message.conversationId,
      received_at: message.receivedAt,
      direction: message.direction,
      web_link: message.webLink,
    });
    parties.set(address, next);
  }

  return [...parties.values()]
    .filter((state) => state.stage !== null)
    .map((state) => buildRecord(state, { currency }))
    .sort((a, b) => b.sourceVersion - a.sourceVersion);
}

function buildRecord(state, { currency }) {
  const name = state.name ?? state.personName ?? state.address;
  const stageEvents = state.events.filter((event) => event.stage);
  const decisive = [...stageEvents].reverse().find((event) => event.stage === state.stage);
  const payload = {
    title: name,
    counterparty: name,
    status: "captured",
    stage: state.stage,
    stage_label: STAGE_LABELS[state.stage],
    stage_reason: decisive?.reason ?? null,
    units: state.units,
    next_action: nextAction(state),
    capture: {
      schema: CAPTURE_SCHEMA,
      ruleset: RULESET_REVISION,
      party_address: state.address,
      contact_name: state.personName,
      first_at: new Date(state.firstMs).toISOString(),
      last_at: new Date(state.lastMs).toISOString(),
      last_direction: state.lastDirection,
      last_outbound_at: state.lastOutboundAt ?? null,
      message_count: state.events.length,
      events: state.events.slice(-MAX_EVENTS),
    },
    evidence: state.evidence.slice(-MAX_EVIDENCE),
  };
  if (state.monthlyFeeCents !== null) {
    payload.monthly_fee_cents = state.monthlyFeeCents;
    payload.amount_cents = state.monthlyFeeCents * 12;
    payload.amount_basis = "12 × quoted monthly fee";
    payload.currency = currency;
  }
  return {
    kind: "deal",
    externalRef: `party:${state.address}`,
    sourceSystem: CAPTURE_SOURCE_SYSTEM,
    // Strictly increases with each new message and with each rules revision.
    sourceVersion: state.lastMs * 100 + RULESET_REVISION,
    payload,
  };
}

export { CAPTURE_STAGES };
