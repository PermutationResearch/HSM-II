#!/usr/bin/env node
// Exports one company's governed ledger as receipt.v1 (docs/company-os/RECEIPT_V1.md).
//
//   node scripts/company-os-receipts.mjs --company <company_id> [--database-url <url>] > receipts.jsonl
//   node scripts/receipt-verify.mjs receipts.jsonl
//
// One receipt per governance_events row, in the company journal's order, sealed
// rows only. The journal is append-only, so a later export starts with the same
// receipts and hashes. Reads run in one READ ONLY transaction under the
// company's tenant context.
import { parseArgs } from "node:util";
import { pathToFileURL } from "node:url";
import { databaseUrl, NO_DATABASE_URL, runPsqlReadOnly } from "./lib/company-os-db.mjs";
import { canonical, receiptHash, sha256 } from "./receipt-verify.mjs";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
// Effect classes Company OS marks as able to leave the host transaction
// (EffectClass::requires_verification in crates/hsm-api-contract/src/extension.rs).
const LEAVING_EFFECTS = new Set([
  "external_mutation",
  "financial_effect",
  "communication_effect",
  "identity_or_permission_change",
  "destructive_effect",
]);
// Extension-effect states recorded only after the effect was attempted outside.
const ATTEMPTED = new Set(["committed", "reconciliation_required"]);
const FAILED = new Set(["failed", "reconciliation_required"]);
const REVIEW_DELIVERY = "review_delivery_connector_receipt";
// The read-only login first; the runtime login also may SET ROLE hsm_company_readonly.
const READ_ONLY_URL_NAMES = [
  "HSM_COMPANY_OS_READ_ONLY_DATABASE_URL",
  "HSM_COMPANY_OS_DATABASE_URL",
  "DATABASE_URL",
];
export const HIDDEN_ROWS = "hidden_sealed_rows";

const UTC = (column) => `to_char(${column} AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"')`;

// Login roles are NOINHERIT: a session holds no privileges until it sets a group role.
export const SQL = `BEGIN;
SET LOCAL ROLE hsm_company_readonly;
SELECT company_set_tenant_context(:'company'::uuid);
SELECT '${HIDDEN_ROWS}'
 WHERE EXISTS (SELECT 1 FROM company_journal_entries j
                WHERE j.company_id = :'company'::uuid AND j.source_table = 'governance_events_stored'
                  AND NOT EXISTS (SELECT 1 FROM governance_events g WHERE g.company_id = j.company_id AND g.id = j.source_id));
SELECT jsonb_build_object(
  'ledger', jsonb_build_object(
    'id', g.id, 'company_id', g.company_id, 'actor', g.actor, 'action', g.action,
    'subject_type', g.subject_type, 'subject_id', g.subject_id, 'payload', g.payload,
    'origin', g.origin, 'family', g.family, 'created_at', ${UTC("g.created_at")}),
  'journal_entry_hash', j.entry_hash,
  -- Every governed receipt has origin 'system', so the kind comes from the actor.
  -- Company OS counts an agent row without a model adapter as a human.
  'actor_kind', CASE
    WHEN g.actor LIKE 'human-membership:%' THEN 'human'
    WHEN EXISTS (SELECT 1 FROM company_agents a
                  WHERE a.company_id = g.company_id AND a.name = g.actor AND a.adapter_type IS NULL) THEN 'human'
    WHEN EXISTS (SELECT 1 FROM company_agents a
                  WHERE a.company_id = g.company_id AND a.name = g.actor) THEN 'agent'
    ELSE 'service' END,
  'effect', (
    SELECT jsonb_build_object(
      'class', o.effect, 'state', e.state,
      'request', COALESCE((SELECT c.policy_input_digest FROM company_extension_effect_policy_challenges c
                            WHERE c.company_id = e.company_id AND c.operation_id = e.operation_id
                            ORDER BY c.created_at DESC LIMIT 1), o.input_digest),
      'approval', (SELECT jsonb_build_object('by', h.principal, 'at', ${UTC("h.created_at")}, 'request', h.policy_input_digest)
                     FROM company_extension_effect_human_approvals h
                    WHERE h.company_id = e.company_id AND h.operation_id = e.operation_id AND h.decision = 'approved'
                    ORDER BY h.created_at DESC LIMIT 1))
      FROM company_extension_effect_events e
      JOIN company_extension_effect_operations o ON o.company_id = e.company_id AND o.operation_id = e.operation_id
     WHERE e.company_id = g.company_id AND e.receipt_id = g.id),
  'review', CASE WHEN g.action = '${REVIEW_DELIVERY}' THEN (
    SELECT jsonb_build_object(
      'request', b.payload_digest,
      'approval', (SELECT jsonb_build_object('by', ap.approved_by, 'at', ${UTC("ap.created_at")}, 'request', ap.payload_digest)
                     FROM company_review_delivery_approvals ap
                    WHERE ap.company_id = b.company_id AND ap.delivery_batch_id = b.id))
      FROM company_review_delivery_batches b
     WHERE b.company_id = g.company_id AND b.id::text = g.subject_id) END
)::text
  FROM governance_events g
  JOIN company_journal_entries j
    ON j.company_id = g.company_id AND j.source_table = 'governance_events_stored' AND j.source_id = g.id
 WHERE g.company_id = :'company'::uuid
 ORDER BY j.seq;
COMMIT;
`;

const hex = (digest) => digest.replace(/^sha256:/i, "").toLowerCase();

// One ledger row (as the SQL above returns it) as receipt.v1, without seq, prev and hash.
export function receiptBody(row) {
  const { ledger, effect = null, review = null } = row;
  // A review delivery posts findings through a connector, so it is external even
  // when its batch row is missing; a missing approval then fails rule 3 visibly.
  const external =
    ledger.action === REVIEW_DELIVERY ||
    (effect !== null && LEAVING_EFFECTS.has(effect.class) && ATTEMPTED.has(effect.state));
  const approval = review?.approval ?? effect?.approval ?? null;
  return {
    schema: "receipt.v1",
    id: `company_os:governance:${ledger.id}`,
    system: "company_os",
    tenant: ledger.company_id,
    at: ledger.created_at,
    actor: `${row.actor_kind}:${ledger.actor}`,
    action: ledger.action,
    external,
    request: review?.request
      ? hex(review.request)
      : effect?.request
        ? hex(effect.request)
        : sha256(canonical(ledger.payload)),
    approval: approval && {
      by: `human:${approval.by}`,
      at: approval.at,
      request: hex(approval.request),
    },
    outcome: ledger.action.endsWith("_refused")
      ? "refused"
      : effect && FAILED.has(effect.state)
        ? "failed"
        : "executed",
    evidence: [sha256(canonical(ledger)), row.journal_entry_hash],
  };
}

// Rows in journal order as one chained receipt.v1 log.
export function toReceipts(rows) {
  let prev = null;
  return rows.map((row, index) => {
    const body = { ...receiptBody(row), seq: index + 1, prev };
    const receipt = { ...body, hash: receiptHash(body) };
    prev = receipt.hash;
    return receipt;
  });
}

// psql output: tenant-context and marker lines, then one JSON row per line.
export function parseRows(output) {
  const lines = output.split("\n").map((line) => line.trim());
  if (lines.includes(HIDDEN_ROWS)) {
    throw new Error(
      "some sealed ledger rows are hidden from this role (a retention cutoff?); v1 exports only complete chains",
    );
  }
  return lines.filter((line) => line.startsWith("{")).map((line) => JSON.parse(line));
}

function main(argv) {
  const { values } = parseArgs({
    args: argv,
    options: {
      company: { type: "string" },
      "database-url": { type: "string" },
      help: { type: "boolean" },
    },
  });
  if (values.help || !UUID.test(values.company ?? "")) {
    console.error(
      "usage: node scripts/company-os-receipts.mjs --company <company_id> [--database-url <url>]",
    );
    return values.help ? 0 : 2;
  }
  const url = databaseUrl(values["database-url"], READ_ONLY_URL_NAMES);
  if (!url) {
    console.error(`company-os-receipts: ${NO_DATABASE_URL}`);
    return 2;
  }
  let receipts;
  try {
    receipts = toReceipts(parseRows(runPsqlReadOnly(url, SQL, { company: values.company })));
  } catch (error) {
    console.error(`company-os-receipts: ${error.message}`);
    return 1;
  }
  for (const receipt of receipts) process.stdout.write(`${JSON.stringify(receipt)}\n`);
  console.error(`company-os-receipts: ${receipts.length} receipts`);
  return 0;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href)
  process.exitCode = main(process.argv.slice(2));
