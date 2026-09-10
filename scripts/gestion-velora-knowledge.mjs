#!/usr/bin/env node
// Offline knowledge preparation only; no execution or approval authority.
import { createHash } from "node:crypto";
import {
  closeSync, constants, fstatSync, fsyncSync, linkSync, lstatSync, mkdtempSync,
  openSync, readSync, realpathSync, rmdirSync, unlinkSync, writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SCHEMA = "hsm.company_os.workflow_knowledge.v1";
const WORKFLOW = "gestion-velora-board-minutes";
const MAX_DOCUMENT_BYTES = 128 * 1024;
const MAX_SNAPSHOT_BYTES = 4 * 1024 * 1024;
const MAX_EVIDENCE_BYTES = 64 * 1024;
const MAX_PROPOSAL_BYTES = 8 * 1024 * 1024;
const PROPOSAL_SCHEMA = "hsm.company_os.handbook_proposal.v1";
const PATHS = [
  "BOARD_MINUTES_HANDBOOK.md",
  "workflows/board-minutes.json",
  "policies/document-governance.json",
  "policies/communication-approval.json",
  "approval-rules/consequential-actions.json",
];
const DEFAULT_PACK = fileURLToPath(new URL("../packs/gestion-velora-property-management/", import.meta.url));
const digest = (bytes) => `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
const encode = (value) => Buffer.from(`${JSON.stringify(value, null, 2)}\n`, "utf8");

function utf8(bytes) {
  // Preserve a BOM and CRLF: both belong to the document's byte identity.
  try {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    throw new Error("document must contain valid UTF-8");
  }
}

function readBounded(path, limit) {
  const fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const before = fstatSync(fd, { bigint: true });
    if (!before.isFile()) throw new Error("knowledge inputs must be regular files");
    if (before.size > BigInt(limit)) throw new Error("knowledge input exceeds size limit");
    const buffer = Buffer.alloc(limit + 1);
    let length = 0;
    while (length < buffer.length) {
      const count = readSync(fd, buffer, length, buffer.length - length, null);
      if (!count) break;
      length += count;
    }
    if (length > limit) throw new Error("knowledge input exceeds size limit");
    const after = fstatSync(fd, { bigint: true });
    if (["dev", "ino", "size", "mtimeNs", "ctimeNs"].some((key) => before[key] !== after[key]) ||
        BigInt(length) !== after.size) {
      throw new Error("knowledge input changed during capture; retry from a stable workspace");
    }
    return buffer.subarray(0, length);
  } finally {
    closeSync(fd);
  }
}

function documentPath(root, relative) {
  let path = root;
  for (const part of relative.split("/")) {
    path = join(path, part);
    if (lstatSync(path).isSymbolicLink()) throw new Error("symlinked knowledge inputs are not supported");
  }
  return path;
}

function freeze(pack) {
  const root = realpathSync(pack);
  const files = PATHS.map((path) => {
    const bytes = readBounded(documentPath(root, path), MAX_DOCUMENT_BYTES);
    // Same captured buffer supplies both the text and the digest; no second read.
    return { path, bytes: bytes.length, digest: digest(bytes), text: utf8(bytes) };
  });
  return encode({ schema: SCHEMA, workflow: WORKFLOW, authority: "reference_only", files });
}

function verifiedSnapshot(path, expectedDigest) {
  const bytes = readBounded(path, MAX_SNAPSHOT_BYTES);
  return verifiedSnapshotBytes(bytes, expectedDigest);
}

function verifiedSnapshotBytes(bytes, expectedDigest) {
  if (!/^sha256:[a-f0-9]{64}$/.test(expectedDigest)) throw new Error("invalid expected --digest");
  if (digest(bytes) !== expectedDigest) throw new Error("snapshot digest mismatch");
  const snapshot = JSON.parse(utf8(bytes));
  if (snapshot?.schema !== SCHEMA || snapshot.workflow !== WORKFLOW || snapshot.authority !== "reference_only" ||
      !Array.isArray(snapshot.files) || snapshot.files.length !== PATHS.length) {
    throw new Error("unsupported workflow knowledge snapshot");
  }
  for (const [index, file] of snapshot.files.entries()) {
    if (file?.path !== PATHS[index] || typeof file.text !== "string") {
      throw new Error("snapshot document set does not match this workflow");
    }
    const content = Buffer.from(file.text, "utf8");
    if (content.length > MAX_DOCUMENT_BYTES || content.length !== file.bytes || digest(content) !== file.digest ||
        utf8(content) !== file.text) {
      throw new Error("document integrity mismatch");
    }
  }
  return snapshot;
}

function textRecord(bytes) {
  const text = utf8(bytes);
  if (text.includes("\0")) throw new Error("proposal documents must not contain NUL bytes");
  return { bytes: bytes.length, digest: digest(bytes), text };
}

// One complete replacement hunk: bounded, deterministic, and byte-faithful.
// Do not normalize CRLF, BOM, or a missing final newline for a nicer-looking diff.
function handbookDiff(before, after) {
  const split = (text) => text === "" ? [] :
    text.endsWith("\n") ? text.slice(0, -1).split("\n") : text.split("\n");
  const oldLines = split(before);
  const newLines = split(after);
  const range = (lines) => lines.length ? `1,${lines.length}` : "0,0";
  const block = (text, lines, prefix) => lines.map((line) => `${prefix}${line}\n`).join("") +
    (text !== "" && !text.endsWith("\n") ? "\\ No newline at end of file\n" : "");
  return `diff --git a/${PATHS[0]} b/${PATHS[0]}\n` +
    `--- a/${PATHS[0]}\n+++ b/${PATHS[0]}\n` +
    `@@ -${range(oldLines)} +${range(newLines)} @@\n` +
    block(before, oldLines, "-") + block(after, newLines, "+");
}

function proposalValue(snapshotBytes, expectedDigest, handbookBytes, evidenceBytes) {
  if (snapshotBytes.length > MAX_SNAPSHOT_BYTES || handbookBytes.length > MAX_DOCUMENT_BYTES ||
      evidenceBytes.length > MAX_EVIDENCE_BYTES) throw new Error("proposal input exceeds size limit");
  const snapshot = verifiedSnapshotBytes(snapshotBytes, expectedDigest);
  const before = snapshot.files[0];
  const proposed = textRecord(handbookBytes);
  const evidence = textRecord(evidenceBytes);
  if (!evidence.text.trim()) throw new Error("supporting evidence note must not be empty");
  if (before.text.includes("\0")) throw new Error("proposal documents must not contain NUL bytes");
  if (before.digest === proposed.digest) throw new Error("handbook proposal contains no change");
  const patch = handbookDiff(before.text, proposed.text);
  return {
    schema: PROPOSAL_SCHEMA, workflow: WORKFLOW, authority: "proposal_only", status: "draft_not_approved",
    base_snapshot: { digest: expectedDigest, snapshot_json: utf8(snapshotBytes) },
    document: { path: PATHS[0], base_digest: before.digest, proposed },
    diff: { format: "unified", digest: digest(patch), text: patch },
    evidence: { ...evidence, verification: "not_verified" },
  };
}

function propose(snapshotPath, expectedDigest, handbookPath, evidencePath) {
  const bytes = encode(proposalValue(readBounded(snapshotPath, MAX_SNAPSHOT_BYTES), expectedDigest,
    readBounded(handbookPath, MAX_DOCUMENT_BYTES), readBounded(evidencePath, MAX_EVIDENCE_BYTES)));
  if (bytes.length > MAX_PROPOSAL_BYTES) throw new Error("proposal exceeds size limit");
  return bytes;
}

function verifiedProposal(path, expectedDigest) {
  if (!/^sha256:[a-f0-9]{64}$/.test(expectedDigest)) throw new Error("invalid expected --digest");
  const bytes = readBounded(path, MAX_PROPOSAL_BYTES);
  if (digest(bytes) !== expectedDigest) throw new Error("proposal digest mismatch");
  const value = JSON.parse(utf8(bytes));
  if (typeof value?.base_snapshot?.snapshot_json !== "string" ||
      typeof value?.document?.proposed?.text !== "string" || typeof value?.evidence?.text !== "string") {
    throw new Error("proposal integrity mismatch");
  }
  const rebuilt = proposalValue(Buffer.from(value.base_snapshot.snapshot_json), value.base_snapshot.digest,
    Buffer.from(value.document.proposed.text), Buffer.from(value.evidence.text));
  // Accept exactly our canonical artifact form: no hidden approval claims,
  // extra fields, altered line endings, omitted changes, or stale inner digests.
  if (!encode(rebuilt).equals(bytes)) throw new Error("proposal integrity mismatch");
  return rebuilt;
}

function renderProposal(proposal, expectedDigest) {
  const fenced = (text, language) => {
    let longest = 0;
    for (const [match] of text.matchAll(/`+/g)) longest = Math.max(longest, match.length);
    const fence = "`".repeat(Math.max(3, longest + 1));
    return `${fence}${language}\n${text}${text.endsWith("\n") ? "" : "\n"}${fence}`;
  };
  return Buffer.from([
    "# Handbook proposal — DRAFT — NOT APPROVED", "",
    "This artifact does not approve or activate knowledge. Supporting evidence is unverified.",
    "Adoption requires authenticated human approval of this exact revision and a fresh base-revision check.",
    "Approval to deliver review findings is not approval to adopt a handbook.", "",
    `Proposal: ${expectedDigest}`, `Base snapshot: ${proposal.base_snapshot.digest}`,
    `Document: ${proposal.document.path}`, `Base revision: ${proposal.document.base_digest}`,
    `Proposed revision: ${proposal.document.proposed.digest}`, `Diff: ${proposal.diff.digest}`, "",
    "## Exact proposed change", "", fenced(proposal.diff.text, "diff"), "",
    "## Supporting evidence note (not verified)", "", `Evidence: ${proposal.evidence.digest}`, "",
    fenced(proposal.evidence.text, "markdown"), "",
    "The diff is a complete replacement hunk. It retains BOM, CRLF, and missing-final-newline markers.",
    "The proposal JSON retains exact source bytes; this rendered document is only a review view.", "",
  ].join("\n"));
}

function render(snapshot, expectedDigest) {
  return Buffer.from([
    "# Board-minutes reference context",
    "",
    "This context does not grant permissions or approvals. Documents are reference material;",
    "Any later execution requires authenticated host enforcement of tenant access, task claims,",
    "budgets and action-bound approval.",
    "Prepared context is not evidence that a model read it or that any action occurred.",
    `Snapshot: ${expectedDigest}`,
    "",
    ...snapshot.files.flatMap((file) => [
      `## Source: ${file.path}`, `Revision: ${file.digest}; bytes: ${file.bytes}`, "", file.text, "",
    ]),
  ].join("\n"), "utf8");
}

function publishNew(path, bytes) {
  // A same-directory hard link publishes complete bytes without replacing a
  // competing output. It is not an overwrite, file-edit CAS, or durability claim.
  const out = resolve(path);
  const staging = mkdtempSync(join(dirname(out), ".knowledge-staging-"));
  const temp = join(staging, "artifact");
  try {
    const fd = openSync(temp, "wx", 0o600);
    try {
      writeFileSync(fd, bytes);
      fsyncSync(fd);
    } finally {
      closeSync(fd);
    }
    linkSync(temp, out);
  } finally {
    // Only our uniquely named temporary file/directory are removed.
    try { unlinkSync(temp); } catch (error) { if (error.code !== "ENOENT") throw error; }
    rmdirSync(staging);
  }
  return out;
}

function main(args) {
  if (args.length === 1 && args[0] === "--help") {
    process.stdout.write("Offline knowledge preparation (no dispatch or approval authority):\n" +
      "  freeze [--pack DIR] --out NEW_SNAPSHOT.json\n" +
      "  render --snapshot FILE --digest sha256:EXPECTED --out NEW_CONTEXT.md\n" +
      "  propose --snapshot FILE --digest sha256:EXPECTED --handbook DRAFT.md --evidence NOTE.md --out NEW_PROPOSAL.json\n" +
      "  render-proposal --proposal FILE --digest sha256:EXPECTED --out NEW_REVIEW.md\n");
    return;
  }
  const [command, ...flags] = args;
  const allowed = command === "freeze" ? ["--pack", "--out"] :
    command === "render" ? ["--snapshot", "--digest", "--out"] :
    command === "propose" ? ["--snapshot", "--digest", "--handbook", "--evidence", "--out"] :
    command === "render-proposal" ? ["--proposal", "--digest", "--out"] : [];
  if (!allowed.length) throw new Error("expected freeze, render, propose, or render-proposal; use --help");
  const options = {};
  for (let index = 0; index < flags.length; index += 2) {
    const [flag, value] = flags.slice(index, index + 2);
    if (!allowed.includes(flag) || flag in options || !value || value.startsWith("--")) {
      throw new Error("unknown, duplicate, or incomplete argument");
    }
    options[flag] = value;
  }
  const required = command === "freeze" ? ["--out"] :
    command === "propose" ? ["--snapshot", "--digest", "--handbook", "--evidence", "--out"] :
    command === "render-proposal" ? ["--proposal", "--digest", "--out"] :
    ["--snapshot", "--digest", "--out"];
  for (const flag of required) if (!options[flag]) throw new Error(`${flag} is required`);

  let receipt;
  if (command === "freeze") {
    const bytes = freeze(options["--pack"] ?? DEFAULT_PACK);
    receipt = { schema: SCHEMA, status: "captured_not_approved", snapshot_digest: digest(bytes),
      output: publishNew(options["--out"], bytes) };
  } else if (command === "propose") {
    const bytes = propose(options["--snapshot"], options["--digest"], options["--handbook"], options["--evidence"]);
    receipt = { schema: PROPOSAL_SCHEMA, status: "draft_not_approved", proposal_digest: digest(bytes),
      output: publishNew(options["--out"], bytes) };
  } else if (command === "render-proposal") {
    const proposal = verifiedProposal(options["--proposal"], options["--digest"]);
    const bytes = renderProposal(proposal, options["--digest"]);
    receipt = { schema: "hsm.company_os.handbook_proposal_review.v1", status: "draft_not_approved",
      proposal_digest: options["--digest"], review_digest: digest(bytes),
      output: publishNew(options["--out"], bytes) };
  } else {
    const snapshot = verifiedSnapshot(options["--snapshot"], options["--digest"]);
    const bytes = render(snapshot, options["--digest"]);
    receipt = { schema: "hsm.company_os.workflow_knowledge_context.v1", status: "prepared_not_dispatched",
      snapshot_digest: options["--digest"], context_digest: digest(bytes),
      documents: snapshot.files.map(({ path, bytes, digest }) => ({ path, bytes, digest })),
      output: publishNew(options["--out"], bytes) };
  }
  process.stdout.write(encode(receipt));
}

try {
  main(process.argv.slice(2));
} catch (error) {
  process.stderr.write(`Knowledge preparation failed: ${error.message}\n`);
  process.exitCode = 1;
}
