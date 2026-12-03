#!/usr/bin/env node
// Verifies receipt.v1 logs. Spec: docs/company-os/RECEIPT_V1.md
//
//   node scripts/receipt-verify.mjs receipts.jsonl
//
// Three rules: each hash matches its receipt, each chain has no gap, and every
// external action a human approved, for that exact request, before it ran.
// Exit 0 when every receipt passes, 1 when any fails, 2 when the input is unreadable.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const SHA256 = /^[0-9a-f]{64}$/;
const UTC = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d{1,9}))?Z$/;
const PRINCIPAL = /^(agent|human|service):.+$/;
const OUTCOMES = new Set(["executed", "refused", "failed"]);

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

// Fixed-width UTC timestamps can be compared without losing fractions to Date's milliseconds.
function utcKey(value) {
  if (typeof value !== "string") return null;
  const match = UTC.exec(value);
  if (!match) return null;
  const [, second, fraction = ""] = match;
  const wholeSecond = new Date(`${second}Z`);
  if (!Number.isFinite(wholeSecond.getTime()) || wholeSecond.toISOString() !== `${second}.000Z`)
    return null;
  return `${second}.${fraction.padEnd(9, "0")}Z`;
}

const isPrincipal = (value) => typeof value === "string" && PRINCIPAL.test(value);

// The first field a receipt is missing or malforms, or null.
function invalidField(r) {
  const string = (v) => typeof v === "string" && v.length > 0;
  const approvalOk = (a) =>
    a === null ||
    (typeof a === "object" &&
      isPrincipal(a.by) &&
      utcKey(a.at) !== null &&
      SHA256.test(a.request ?? ""));
  const checks = {
    schema: r.schema === "receipt.v1",
    id: string(r.id),
    system: string(r.system),
    tenant: string(r.tenant),
    seq: Number.isInteger(r.seq) && r.seq >= 1,
    prev: r.prev === null || SHA256.test(r.prev ?? ""),
    at: utcKey(r.at) !== null,
    actor: isPrincipal(r.actor),
    action: string(r.action),
    external: typeof r.external === "boolean",
    request: SHA256.test(r.request ?? ""),
    approval: approvalOk(r.approval),
    outcome: OUTCOMES.has(r.outcome),
    evidence:
      Array.isArray(r.evidence) && r.evidence.length > 0 && r.evidence.every((e) => SHA256.test(e)),
    hash: SHA256.test(r.hash ?? ""),
  };
  return Object.keys(checks).find((field) => !checks[field]) ?? null;
}

// Receipts must be in seq order within each chain; chains may interleave.
export function verifyReceipts(receipts) {
  const problems = [];
  const heads = new Map();
  receipts.forEach((r, index) => {
    const fail = (code, detail) => problems.push({ index, id: r?.id ?? null, code, detail });
    const field = r !== null && typeof r === "object" ? invalidField(r) : "receipt";
    if (field) return fail("invalid_field", field);

    if (receiptHash(r) !== r.hash)
      fail("hash_mismatch", "the receipt was changed after it was hashed");

    const chain = `${r.system}/${r.tenant}`;
    const head = heads.get(chain);
    const expectedSeq = head ? head.seq + 1 : 1;
    if (r.seq !== expectedSeq)
      fail("seq_gap", `${chain}: expected seq ${expectedSeq}, got ${r.seq}`);
    if (r.prev !== (head ? head.hash : null))
      fail("prev_mismatch", `${chain}: prev does not match the previous receipt`);
    heads.set(chain, { seq: r.seq, hash: r.hash });

    if (r.external && r.outcome !== "refused") {
      const a = r.approval;
      if (!a) fail("approval_missing", "external action without an approval");
      else if (!a.by.startsWith("human:")) fail("approver_not_human", a.by);
      else if (a.by === r.actor) fail("self_approved", a.by);
      else if (a.request !== r.request)
        fail("approval_request_mismatch", "the approval covers a different request");
      else if (utcKey(a.at) > utcKey(r.at)) fail("approved_after_action", `${a.at} > ${r.at}`);
    }
  });
  return { ok: problems.length === 0, checked: receipts.length, chains: heads.size, problems };
}

function main(path) {
  if (!path) {
    console.error("usage: node scripts/receipt-verify.mjs receipts.jsonl");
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
  const result = verifyReceipts(receipts);
  for (const p of result.problems)
    console.log(`FAIL line ${p.index + 1} (${p.id}): ${p.code}: ${p.detail}`);
  console.log(
    `${result.ok ? "ok" : "failed"}: ${result.checked} receipts, ${result.chains} chains, ${result.problems.length} problems`,
  );
  return result.ok ? 0 : 1;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href)
  process.exitCode = main(process.argv[2]);
