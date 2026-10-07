// Sales-event rules for condo/property-management mailboxes.
//
// Every rule is deterministic and returns the reason it fired, so a reviewer
// can see why a stage was suggested. Rules never decide won or lost: a
// returned contract is suggested as `contract_returned` and a person decides.

/** Stages a capture can suggest, in pipeline order. */
export const CAPTURE_STAGES = ["lead", "in_discussion", "proposal_sent", "contract_sent", "contract_returned"];

export const STAGE_LABELS = {
  lead: "Lead",
  in_discussion: "In discussion",
  proposal_sent: "Proposal sent",
  contract_sent: "Contract sent",
  contract_returned: "Contract returned",
};

export function stageRank(stage) {
  return CAPTURE_STAGES.indexOf(stage);
}

// Words that mean the thread is about managing a building or syndicate.
const MANAGEMENT_SCOPE = /\b(gestion|g[ée]rer|syndic(at)?|copropri[ée]t[ée]s?|copropri[ée]taires|condos?|management|manager|unit[ée]s?\b|portes?\b|r[ée]gie)/i;
const QUOTE_REQUEST = /\b(demande de (soumission|prix|proposition)|request (for|a) (quote|proposal)|quote request|soumission pour la gestion)\b/i;
const WEBSITE_FORM = /\bcontact site web\b|\bwebsite contact\b/i;
const WEBSITE_FORM_SYNDIC = /vous [êe]tes\s*:?\s*syndic|syndicat|copropri[ée]t|\b\d+\s*(unit[ée]s|units|portes|condos)\b|gestionnaire/i;
const PROPOSAL = /\b(proposition (de gestion|contractuelle|pour)|management proposal|proposal for managing|offre de gestion|notre proposition|our proposal)\b/i;
const CONTRACT = /\bcontrat de gestion\b|\bmanagement (contract|agreement)\b/i;
const MANAGEMENT_SERVICE = /\bservices de gestion\b|\bgestion (de |d['’])?(copropri[ée]t[ée]|condos|syndicat|immeubles?)\b|\bgestion compl[èe]te\b|\bproperty management\b/i;
const FOLLOW_UP = /\b(suivi|follow[- ]?up|relance)\b/i;
const CONTRACT_REQUESTED = /\b(votre|le) contrat (de gestion )?[àa] signer\b|\b(your|the) contract to sign\b/i;
const BOARD_MEETING =/\b(board meeting|rencontre (avec )?(le|du) conseil|conseil d['’]administration)\b/i;
// Inbound pitches from vendors offering services to the company itself.
const VENDOR_PITCH = /\b(offre de services|nos services|we offer|our services|entretien (m[ée]nager|ext[ée]rieur)|nettoyage)\b/i;

/**
 * @typedef {{
 *   id: string, internetMessageId: string, conversationId: string, receivedAt: string,
 *   direction: "inbound" | "outbound", fromAddress: string, fromName: string,
 *   toAddresses: string[], subject: string, preview: string, hasAttachments: boolean, webLink: string
 * }} CaptureMessage
 *
 * @typedef {{ event: string, stage: string | null, reason: string }} CaptureEvent
 */

function text(message) {
  return `${message.subject}\n${message.preview}`;
}

/**
 * Classify one message given what is already known about its thread.
 * `context.stage` is the furthest stage seen so far for this party (or null).
 * Returns null when the message carries no sales signal.
 * @param {CaptureMessage} message
 * @param {{ stage: string | null }} context
 * @returns {CaptureEvent | null}
 */
export function classifyMessage(message, context) {
  const subject = message.subject;
  const body = text(message);
  const known = context.stage !== null;

  if (message.direction === "inbound") {
    if (!known && VENDOR_PITCH.test(body) && !QUOTE_REQUEST.test(subject)) return null;
    if (QUOTE_REQUEST.test(subject) && MANAGEMENT_SCOPE.test(subject)) {
      return { event: "quote_request", stage: "lead", reason: "Inbound request for a management quote" };
    }
    if (WEBSITE_FORM.test(subject) && WEBSITE_FORM_SYNDIC.test(body)) {
      return { event: "website_lead", stage: "lead", reason: "Website contact form from a syndicate or co-owner" };
    }
    if (known && CONTRACT.test(body) && stageRank(context.stage) >= stageRank("contract_sent")) {
      return { event: "contract_returned", stage: "contract_returned", reason: "Prospect replied on the management contract" };
    }
    if (known) {
      return { event: "prospect_reply", stage: null, reason: "Prospect replied" };
    }
    if (CONTRACT_REQUESTED.test(body)) {
      return { event: "contract_requested", stage: "in_discussion", reason: "Prospect asked for the contract to sign" };
    }
    return null;
  }

  // Outbound: only our own messages can move a deal to proposal or contract.
  if (CONTRACT.test(body) && (message.hasAttachments || known)) {
    return { event: "contract_sent", stage: "contract_sent", reason: "Management contract sent" };
  }
  if (PROPOSAL.test(body) && (message.hasAttachments || /\$|tarif|price|frais/i.test(body))) {
    return { event: "proposal_sent", stage: "proposal_sent", reason: "Management proposal sent" };
  }
  if (known && message.hasAttachments && stageRank(context.stage) < stageRank("proposal_sent") && MANAGEMENT_SCOPE.test(body)) {
    return { event: "proposal_sent", stage: "proposal_sent", reason: "Attachment sent in reply to a management lead" };
  }
  if (!known && /^\s*re\s*:/i.test(subject) && MANAGEMENT_SERVICE.test(subject) && message.hasAttachments) {
    // The inbound request may predate the synced window; our attached reply is the evidence.
    return { event: "proposal_sent", stage: "proposal_sent", reason: "Attachment sent in reply to a management-services request" };
  }
  if (!known && FOLLOW_UP.test(subject) && BOARD_MEETING.test(subject)) {
    return { event: "board_follow_up", stage: "in_discussion", reason: "Follow-up after a board meeting" };
  }
  if (known && FOLLOW_UP.test(body)) {
    return { event: "follow_up", stage: null, reason: "Follow-up sent" };
  }
  if (known) {
    return { event: "reply_sent", stage: null, reason: "Reply sent" };
  }
  return null;
}

const SYNDICATE_NAME = [
  /\b(SDC\s+[\p{L}\d][\p{L}\d' .-]{1,40}?)(?=\s*(?:[-—–,|:(]|\.(?:\s|$)|$|\s{2}))/iu,
  /\b(Syndicat (?:des|de la|du) copropri[ée]t(?:[ée]|aires)\s+[\p{L}\d][\p{L}\d' .-]{1,40}?)(?=\s*(?:[-—–,|:(]|\.(?:\s|$)|$|\s{2}))/iu,
  /\bfollow[- ]?up on ([\p{L}\d][\p{L}\d' .-]{1,40}?) board meeting/iu,
  /\bproposition de gestion,?\s+([\p{L}\d][\p{L}\d' .-]{1,40}?)$/iu,
];

/** A syndicate or building name stated in the subject (preferred) or preview, if any. */
export function extractAccountName(subject, preview = "") {
  for (const source of [subject, preview.slice(0, 400)]) {
    for (const pattern of SYNDICATE_NAME) {
      const match = source.match(pattern);
      if (match) return match[1].trim().replace(/\s+/g, " ");
    }
  }
  return null;
}

const UNITS = /\b(\d{1,4})[\s-]*(?:unit[ée]s?|units?|portes|condos|maisons de ville)\b/i;

export function extractUnits(textValue) {
  const match = textValue.match(UNITS);
  if (!match) return null;
  const units = Number(match[1]);
  return units > 0 && units < 10_000 ? units : null;
}

const MONTHLY_FEE = [
  /soit\s+(\d[\d\s.,]*)\s*\$\s*par mois/i,
  /(\d[\d\s.,]*)\s*\$\s*par mois/i,
  /\$\s?(\d[\d,]*(?:\.\d{1,2})?)\s*(?:per month|\/\s*month|a month)/i,
];

/** Quoted monthly fee in cents, when a proposal states one. */
export function extractMonthlyFeeCents(textValue) {
  for (const pattern of MONTHLY_FEE) {
    const match = textValue.match(pattern);
    if (!match) continue;
    const normalized = match[1].replace(/\s/g, "").replace(/,(\d{2})$/, ".$1").replace(/,/g, "");
    const amount = Number(normalized);
    if (Number.isFinite(amount) && amount > 0 && amount < 1_000_000) return Math.round(amount * 100);
  }
  return null;
}
