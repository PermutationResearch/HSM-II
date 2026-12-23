#!/usr/bin/env node
// Verifies receipt.v1 logs. Spec: docs/company-os/RECEIPT_V1.md
//
//   node scripts/receipt-verify.mjs receipts.jsonl [--head <system>/<tenant>=<seq>:<hash>]...
//
// Three rules: each hash matches its receipt, each chain has no gap, and every
// external action a human approved, for that exact request, before it ran.
// Receipts are not signed, so a file rewritten and re-hashed from some point on,
// or cut short at the end, still passes those rules. Each --head is a chain head
// an earlier run printed: the log must still contain that receipt.
// Exit 0 when every receipt passes, 1 when any fails, 2 when the input is unreadable.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

const SHA256 = /^[0-9a-f]{64}$/;
const UTC = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?Z$/;
const PRINCIPAL = /^(agent|human|service):.+$/;
const OUTCOMES = new Set(["executed", "refused", "failed"]);
const FIELDS = new Set([
  "schema",
  "id",
  "system",
  "tenant",
  "seq",
  "prev",
  "at",
  "actor",
  "action",
  "external",
  "request",
  "approval",
  "outcome",
  "evidence",
  "hash",
]);
const APPROVAL_FIELDS = new Set(["by", "at", "request"]);

const is = (pattern, value) => typeof value === "string" && pattern.test(value);

// Nanoseconds since the epoch, or null when the text is not a real UTC instant.
// The pattern alone accepts month 99, and Date.parse rolls 30 February into March.
export function instant(text) {
  const match = typeof text === "string" ? UTC.exec(text) : null;
  if (!match) return null;
  const [year, month, day, hour, minute, second] = match.slice(1, 7).map(Number);
  const date = new Date(Date.UTC(year, month - 1, day, hour, minute, second));
  const real =
    date.getUTCFullYear() === year &&
    date.getUTCMonth() === month - 1 &&
    date.getUTCDate() === day &&
    date.getUTCHours() === hour &&
    date.getUTCMinutes() === minute &&
    date.getUTCSeconds() === second;
  return real
    ? BigInt(date.getTime()) * 1_000_000n + BigInt((match[7] ?? "").padEnd(9, "0"))
    : null;
}

// A principal's name without its kind: "agent:Bot" and "human:bot" are one name.
const nameOf = (principal) =>
  principal
    .slice(principal.indexOf(":") + 1)
    .trim()
    .toLowerCase();

// Sorted-key JSON with no whitespace: RFC 8785 (JCS).
export function canonical(value) {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value !== null && typeof value === "object") {
    const keys = Object.keys(value).sort();
    return `{${keys.map((key) => `${JSON.stringify(key)}:${canonical(value[key])}`).join(",")}}`;
  }
  if (typeof value === "number" && !Number.isFinite(value)) throw new Error("non-finite number");
  return JSON.stringify(value);
}

export const sha256 = (text) => createHash("sha256").update(text, "utf8").digest("hex");

export function receiptHash(receipt) {
  const { hash, ...body } = receipt;
  return sha256(canonical(body));
}

// The first field a receipt is missing, malforms or should not have, or null.
function invalidField(r) {
  const string = (v) => typeof v === "string" && v.length > 0;
  const approvalOk = (a) =>
    a === null ||
    (typeof a === "object" &&
      !Array.isArray(a) &&
      Object.keys(a).every((key) => APPROVAL_FIELDS.has(key)) &&
      is(PRINCIPAL, a.by) &&
      instant(a.at) !== null &&
      is(SHA256, a.request));
  const checks = {
    schema: r.schema === "receipt.v1",
    id: string(r.id),
    system: string(r.system),
    tenant: string(r.tenant),
    seq: Number.isInteger(r.seq) && r.seq >= 1,
    prev: r.prev === null || is(SHA256, r.prev),
    at: instant(r.at) !== null,
    actor: is(PRINCIPAL, r.actor),
    action: string(r.action),
    external: typeof r.external === "boolean",
    request: is(SHA256, r.request),
    approval: approvalOk(r.approval),
    outcome: OUTCOMES.has(r.outcome),
    evidence:
      Array.isArray(r.evidence) && r.evidence.length > 0 && r.evidence.every((e) => is(SHA256, e)),
    hash: is(SHA256, r.hash),
  };
  return (
    Object.keys(checks).find((field) => !checks[field]) ??
    Object.keys(r).find((field) => !FIELDS.has(field)) ??
    null
  );
}

// Receipts must be in seq order within each chain; chains may interleave.
// `heads` maps a chain ("system/tenant") to a `{ seq, hash }` kept from an earlier run.
export function verifyReceipts(receipts, { heads: kept = {} } = {}) {
  const problems = [];
  const chains = new Map();
  const found = new Set();
  receipts.forEach((r, index) => {
    const fail = (code, detail) => problems.push({ index, id: r?.id ?? null, code, detail });
    const field =
      r !== null && typeof r === "object" && !Array.isArray(r) ? invalidField(r) : "receipt";
    if (field) return fail("invalid_field", field);

    if (receiptHash(r) !== r.hash)
      fail("hash_mismatch", "the receipt was changed after it was hashed");

    const chain = `${r.system}/${r.tenant}`;
    const state = chains.get(chain) ?? { seq: 0, hash: null, ids: new Set(), spent: new Set() };
    chains.set(chain, state);
    if (r.seq !== state.seq + 1)
      fail("seq_gap", `${chain}: expected seq ${state.seq + 1}, got ${r.seq}`);
    if (r.prev !== state.hash)
      fail("prev_mismatch", `${chain}: prev does not match the previous receipt`);
    if (state.ids.has(r.id)) fail("duplicate_id", `${chain}: an earlier receipt has this id`);
    state.ids.add(r.id);
    state.seq = r.seq;
    state.hash = r.hash;
    if (kept[chain]?.seq === r.seq && kept[chain].hash === r.hash) found.add(chain);

    if (r.external && r.outcome !== "refused") {
      const a = r.approval;
      if (!a) fail("approval_missing", "external action without an approval");
      else if (!a.by.startsWith("human:")) fail("approver_not_human", a.by);
      else if (nameOf(a.by) === nameOf(r.actor)) fail("self_approved", a.by);
      else if (a.request !== r.request)
        fail("approval_request_mismatch", "the approval covers a different request");
      else if (instant(a.at) > instant(r.at)) fail("approved_after_action", `${a.at} > ${r.at}`);
      else if (r.outcome === "executed") {
        // One approval is one go-ahead. A retry after a failure may reuse it; a second run may not.
        const approval = canonical(a);
        if (state.spent.has(approval))
          fail("approval_reused", "this approval already covered an executed action");
        state.spent.add(approval);
      }
    }
  });
  for (const [chain, head] of Object.entries(kept)) {
    if (!found.has(chain))
      problems.push({
        index: null,
        id: null,
        code: "head_missing",
        detail: `${chain}: no receipt with seq ${head.seq} and hash ${head.hash}; the log was cut short or rewritten`,
      });
  }
  const heads = Object.fromEntries(
    [...chains].map(([chain, { seq, hash }]) => [chain, { seq, hash }]),
  );
  return {
    ok: problems.length === 0,
    checked: receipts.length,
    chains: chains.size,
    heads,
    problems,
  };
}

// "<system>/<tenant>=<seq>:<hash>" as [chain, { seq, hash }], or null.
function parseHead(text) {
  const match = /^(.+)=(\d+):([0-9a-f]{64})$/.exec(text);
  return match ? [match[1], { seq: Number(match[2]), hash: match[3] }] : null;
}

function main(argv) {
  const usage =
    "usage: node scripts/receipt-verify.mjs receipts.jsonl [--head <system>/<tenant>=<seq>:<hash>]...";
  let path;
  let kept;
  try {
    const { values, positionals } = parseArgs({
      args: argv,
      allowPositionals: true,
      options: { head: { type: "string", multiple: true } },
    });
    kept = (values.head ?? []).map(parseHead);
    if (positionals.length !== 1 || kept.includes(null)) throw new Error("bad arguments");
    [path] = positionals;
  } catch {
    console.error(usage);
    return 2;
  }
  let receipts;
  try {
    receipts = readFileSync(path, "utf8")
      .split("\n")
      .filter((line) => line.trim())
      .map((line) => JSON.parse(line));
  } catch (error) {
    console.error(`cannot read ${path}: ${error.message}`);
    return 2;
  }
  const result = verifyReceipts(receipts, { heads: Object.fromEntries(kept) });
  for (const p of result.problems)
    console.log(
      `FAIL ${p.index === null ? "log" : `line ${p.index + 1} (${p.id})`}: ${p.code}: ${p.detail}`,
    );
  for (const [chain, head] of Object.entries(result.heads))
    console.log(`head ${chain}=${head.seq}:${head.hash}`);
  console.log(
    `${result.ok ? "ok" : "failed"}: ${result.checked} receipts, ${result.chains} chains, ${result.problems.length} problems`,
  );
  return result.ok ? 0 : 1;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href)
  process.exitCode = main(process.argv.slice(2));
