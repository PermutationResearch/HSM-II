import { isRecordValue, isStringValue } from "./runtime-value-predicates.mjs";

/**
 * @typedef {{ connectorKey: string, providerKey: string, accountLabel: string | null, accountRef: string | null }} CompanyEmailConnector
 * @typedef {{ state: "connected" | "disconnected" | "unavailable", connectors: CompanyEmailConnector[] }} CompanyEmailManagement
 */

const EMAIL_NOUN = /\b(email|e-mail|mail|mailbox|inbox|outlook|office\s*365|microsoft\s*365|message|thread)\b/i;
const EMAIL_ACTION = /\b(find|search|locate|read|open|show|check|review|summari[sz]e|triage|draft|write|prepare|reply|respond|answer|send|forward|archive|delete|move|label)\b/i;
const CONNECTOR_SETUP = /\b(connect|configure|set\s*up|setup|sign\s*in|log\s*in|authenticate|install|enable|integrate)\b/i;
const CAPABILITY_ONLY = /^(?:how|what|why|can|could|does|do|is|are)\b.{0,240}\b(company\s+os|email|mail|outlook)\b/i;

/** Operational email turns require live provider evidence, not chat-only recall. */
export function looksLikeCompanyEmailOperationalIntent(text) {
  const candidate = String(text ?? "").trim();
  if (!candidate || !EMAIL_NOUN.test(candidate)) return false;
  if (CONNECTOR_SETUP.test(candidate)) return false;
  if (CAPABILITY_ONLY.test(candidate) && !EMAIL_ACTION.test(candidate.replace(/^\S+\s+/, ""))) return false;
  return EMAIL_ACTION.test(candidate)
    || /\b(?:what|which)\b.{0,100}\b(?:email|message|thread)\b/i.test(candidate);
}

function optionalText(value) {
  return isStringValue(value) && value.trim() ? value.trim() : null;
}

/**
 * Parse only the public email-management projection; never infer account identity.
 * @returns {CompanyEmailManagement}
 */
export function parseCompanyEmailManagement(value) {
  if (!isRecordValue(value)) {
    return { state: "unavailable", connectors: [] };
  }
  const raw = Array.isArray(value.connectors) ? value.connectors : [];
  /** @type {CompanyEmailConnector[]} */
  const connectors = raw.flatMap((item) => {
    if (!isRecordValue(item)) return [];
    if (item.connected !== true || item.managed !== true) return [];
    const connectorKey = optionalText(item.connector_key);
    const providerKey = optionalText(item.provider_key);
    if (!connectorKey || !providerKey) return [];
    return [{
      connectorKey,
      providerKey,
      accountLabel: optionalText(item.account_label),
      accountRef: optionalText(item.account_ref),
    }];
  });
  return {
    state: connectors.length > 0 ? "connected" : "disconnected",
    connectors,
  };
}

export function companyEmailConnectionReply(snapshot) {
  if (snapshot?.state === "disconnected") {
    return "Outlook Mail is not connected for this company. Connect the Microsoft account to search the mailbox. Nothing was sent.";
  }
  if (snapshot?.state === "unavailable") {
    return "I couldn’t verify the company email connection, so I stopped before reading or drafting anything. Nothing was sent.";
  }
  return null;
}

function connectorLine(connector) {
  const account = connector.accountLabel ?? connector.accountRef ?? "mailbox identity unavailable";
  return `- ${connector.connectorKey} (${connector.providerKey}): ${account}`;
}

/** Worker-only execution contract for a verified Company OS email turn. */
export function renderCompanyEmailWorkerPolicy(_operatorText, snapshot) {
  const connected = snapshot?.state === "connected"
    ? snapshot.connectors.map(connectorLine).join("\n")
    : "- No verified managed mailbox was supplied.";
  return [
    "## Company email execution contract",
    "Use only the Company OS managed email connector and its company-scoped account. Never treat Outlook as a desktop application and never fall back to generic UI automation for mailbox work.",
    "Resolve the mailbox from the connected account record; do not infer it from company branding, memory, or the operator’s wording.",
    "Use `company_tool_discover`, then `company_tool_describe`, then `company_tool_call` to search and read the current provider message/thread. Use the returned tool key and explicit account choice; never invent either.",
    "Read the source message before drafting. Preserve its thread/message identifiers and report the evidence used. Link to the existing email case/task when present instead of creating a duplicate.",
    "A draft is not a send. For send/forward/archive/delete/move, show the exact recipients, subject, body, attachments, commitments, dates, and affected case; then pause for revision-bound human approval. Never claim sent without a provider delivery receipt.",
    "Keep provider payloads, tool schemas, internal status chatter, and tool documentation out of the operator reply.",
    "Verified managed email connectors for this turn:",
    connected,
  ].join("\n");
}
