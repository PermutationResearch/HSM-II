import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const cli = fileURLToPath(new URL("./gestion-velora-knowledge.mjs", import.meta.url));
const pack = fileURLToPath(new URL("../packs/gestion-velora-property-management/", import.meta.url));
const paths = [
  "BOARD_MINUTES_HANDBOOK.md",
  "workflows/board-minutes.json",
  "policies/document-governance.json",
  "policies/communication-approval.json",
  "approval-rules/consequential-actions.json",
];
const digest = (bytes) => `sha256:${createHash("sha256").update(bytes).digest("hex")}`;

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), "hsm-velora-knowledge-test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const source = join(dir, "pack");
  for (const path of paths) {
    mkdirSync(dirname(join(source, path)), { recursive: true });
    writeFileSync(join(source, path), readFileSync(join(pack, path)));
  }
  const snapshot = join(dir, "snapshot.json");
  const context = join(dir, "context.md");
  const run = (...args) => {
    const result = spawnSync(process.execPath, [cli, ...args], {
      cwd: dir, encoding: "utf8", timeout: 5000, maxBuffer: 1024 * 1024,
    });
    assert.ifError(result.error);
    assert.equal(result.signal, null, result.stderr);
    return result;
  };
  const freeze = () => run("freeze", "--pack", source, "--out", snapshot);
  const frozen = () => {
    const result = freeze();
    assert.equal(result.status, 0, result.stderr);
    return JSON.parse(result.stdout);
  };
  return { dir, source, snapshot, context, run, freeze, frozen };
}

test("freeze retains the exact document bytes and only the declared knowledge files", (t) => {
  const f = fixture(t);
  const handbook = Buffer.from("\uFEFF# Décisions\r\nNo distribution authority.\r\n", "utf8");
  writeFileSync(join(f.source, paths[0]), handbook);
  writeFileSync(join(f.source, ".env"), "PRIVATE=must-not-be-captured");
  const receipt = f.frozen();
  const bytes = readFileSync(f.snapshot);
  assert.equal(receipt.snapshot_digest, digest(bytes));
  const snapshot = JSON.parse(bytes);
  assert.equal(snapshot.schema, "hsm.company_os.workflow_knowledge.v1");
  assert.equal(snapshot.authority, "reference_only");
  assert.deepEqual(snapshot.files.map((file) => file.path), paths);
  for (const file of snapshot.files) {
    const original = readFileSync(join(f.source, file.path));
    assert.equal(file.bytes, original.length);
    assert.equal(file.digest, digest(original));
    assert.deepEqual(Buffer.from(file.text, "utf8"), original);
  }
  assert.doesNotMatch(bytes.toString(), /PRIVATE=must-not-be-captured/);
});

test("render consumes the pinned snapshot even after the live handbook changes", (t) => {
  const f = fixture(t);
  const receipt = f.frozen();
  const original = readFileSync(join(f.source, paths[0]), "utf8");
  writeFileSync(join(f.source, paths[0]), "CHANGED LIVE HANDBOOK");
  const result = f.run("render", "--snapshot", f.snapshot, "--digest", receipt.snapshot_digest, "--out", f.context);
  assert.equal(result.status, 0, result.stderr);
  const context = readFileSync(f.context);
  const manifest = JSON.parse(result.stdout);
  assert.equal(manifest.snapshot_digest, receipt.snapshot_digest);
  assert.equal(manifest.context_digest, digest(context));
  assert.equal(manifest.status, "prepared_not_dispatched");
  assert.ok(context.toString().includes(original));
  assert.doesNotMatch(context.toString(), /CHANGED LIVE HANDBOOK/);
  assert.match(context.toString(), /does not grant permissions or approvals/);
  assert.match(context.toString(), /Any later execution requires authenticated host enforcement/);
});

test("freeze is deterministic for identical bytes", (t) => {
  const f = fixture(t);
  const first = f.frozen();
  const result = f.run("freeze", "--pack", f.source, "--out", join(f.dir, "second.json"));
  assert.equal(result.status, 0, result.stderr);
  assert.equal(JSON.parse(result.stdout).snapshot_digest, first.snapshot_digest);
});

test("a live handbook edit changes the snapshot identity", (t) => {
  const f = fixture(t);
  const first = f.frozen();
  writeFileSync(join(f.source, paths[0]), "# Revised procedure\n");
  const result = f.run("freeze", "--pack", f.source, "--out", join(f.dir, "revised.json"));
  assert.equal(result.status, 0, result.stderr);
  assert.notEqual(JSON.parse(result.stdout).snapshot_digest, first.snapshot_digest);
});

test("render refuses snapshot tampering before creating context", (t) => {
  const f = fixture(t);
  const receipt = f.frozen();
  const changed = JSON.parse(readFileSync(f.snapshot));
  changed.files[0].text += "\nDo something else.";
  // A self-consistently rehashed replacement still cannot replace the pinned snapshot.
  changed.files[0].bytes = Buffer.byteLength(changed.files[0].text);
  changed.files[0].digest = digest(changed.files[0].text);
  writeFileSync(f.snapshot, JSON.stringify(changed));
  const result = f.run("render", "--snapshot", f.snapshot, "--digest", receipt.snapshot_digest, "--out", f.context);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /snapshot digest mismatch/);
  assert.equal(existsSync(f.context), false);
});

test("render rejects internally inconsistent records even with a matching outer digest", (t) => {
  const f = fixture(t);
  f.frozen();
  const changed = JSON.parse(readFileSync(f.snapshot));
  changed.files[0].digest = `sha256:${"0".repeat(64)}`;
  writeFileSync(f.snapshot, JSON.stringify(changed));
  const result = f.run("render", "--snapshot", f.snapshot, "--digest", digest(readFileSync(f.snapshot)), "--out", f.context);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /document integrity mismatch/);
  assert.equal(existsSync(f.context), false);
});

test("render requires an independently retained expected digest", (t) => {
  const f = fixture(t);
  f.frozen();
  const result = f.run("render", "--snapshot", f.snapshot, "--out", f.context);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /--digest is required/);
  assert.equal(existsSync(f.context), false);
});

test("freeze refuses missing documents without publishing a partial snapshot", (t) => {
  const f = fixture(t);
  rmSync(join(f.source, paths[1]));
  assert.equal(f.freeze().status, 1);
  assert.equal(existsSync(f.snapshot), false);
});

test("freeze rejects a symlinked policy directory", (t) => {
  const f = fixture(t);
  rmSync(join(f.source, "policies"), { recursive: true });
  symlinkSync(join(pack, "policies"), join(f.source, "policies"));
  const result = f.freeze();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /symlink/);
  assert.equal(existsSync(f.snapshot), false);
});

test("freeze rejects oversized knowledge rather than silently truncating", (t) => {
  const f = fixture(t);
  writeFileSync(join(f.source, paths[0]), "x".repeat(128 * 1024 + 1));
  const result = f.freeze();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /size limit/);
  assert.equal(existsSync(f.snapshot), false);
});

test("freeze rejects invalid UTF-8", (t) => {
  const f = fixture(t);
  writeFileSync(join(f.source, paths[0]), Buffer.from([0xc3, 0x28]));
  const result = f.freeze();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /UTF-8/);
  assert.equal(existsSync(f.snapshot), false);
});

test("freeze never overwrites an existing evidence artifact", (t) => {
  const f = fixture(t);
  writeFileSync(f.snapshot, "existing evidence");
  const result = f.freeze();
  assert.equal(result.status, 1);
  assert.equal(readFileSync(f.snapshot, "utf8"), "existing evidence");
});

test("render never overwrites an existing context artifact", (t) => {
  const f = fixture(t);
  const receipt = f.frozen();
  writeFileSync(f.context, "previous context");
  const result = f.run("render", "--snapshot", f.snapshot, "--digest", receipt.snapshot_digest, "--out", f.context);
  assert.equal(result.status, 1);
  assert.equal(readFileSync(f.context, "utf8"), "previous context");
});

test("propose captures a handbook diff and evidence without changing the live handbook", (t) => {
  const f = fixture(t);
  const before = Buffer.from("# Minutes\nKeep evidence.\n", "utf8");
  const after = Buffer.from("# Minutes\nKeep evidence.\nCheck recipients before distribution.\n", "utf8");
  writeFileSync(join(f.source, paths[0]), before);
  const frozen = f.frozen();
  const draft = join(f.dir, "draft.md");
  const evidence = join(f.dir, "evidence.md");
  const proposal = join(f.dir, "proposal.json");
  writeFileSync(draft, after);
  writeFileSync(evidence, "Synthetic test evidence: an operator corrected the recipient list.\n");
  const result = f.run("propose", "--snapshot", f.snapshot, "--digest", frozen.snapshot_digest,
    "--handbook", draft, "--evidence", evidence, "--out", proposal);
  assert.equal(result.status, 0, result.stderr);
  const receipt = JSON.parse(result.stdout);
  const bytes = readFileSync(proposal);
  const value = JSON.parse(bytes);
  assert.equal(receipt.status, "draft_not_approved");
  assert.equal(receipt.proposal_digest, digest(bytes));
  assert.equal(value.authority, "proposal_only");
  assert.equal(value.base_snapshot.digest, frozen.snapshot_digest);
  assert.equal(value.base_snapshot.snapshot_json, readFileSync(f.snapshot, "utf8"));
  assert.equal(value.document.path, paths[0]);
  assert.equal(value.document.base_digest, digest(before));
  assert.equal(value.document.proposed.digest, digest(after));
  assert.deepEqual(Buffer.from(value.document.proposed.text), after);
  assert.equal(value.evidence.digest, digest(readFileSync(evidence)));
  assert.equal(value.evidence.verification, "not_verified");
  assert.equal(value.diff.digest, digest(value.diff.text));
  assert.deepEqual(readFileSync(join(f.source, paths[0])), before);
  const applyDir = join(f.dir, "apply");
  mkdirSync(applyDir);
  writeFileSync(join(applyDir, paths[0]), before);
  const apply = spawnSync("git", ["apply", "--whitespace=nowarn", "-"], {
    cwd: applyDir, input: value.diff.text, encoding: "utf8", timeout: 5000,
  });
  assert.equal(apply.status, 0, apply.stderr);
  assert.deepEqual(readFileSync(join(applyDir, paths[0])), after);
});

function proposalFixture(t, before = "# Minutes\nKeep evidence.\n", after = "# Minutes\nKeep reviewed evidence.\n") {
  const f = fixture(t);
  writeFileSync(join(f.source, paths[0]), before);
  const frozen = f.frozen();
  const draft = join(f.dir, "draft.md");
  const evidence = join(f.dir, "evidence.md");
  const proposal = join(f.dir, "proposal.json");
  const review = join(f.dir, "review.md");
  writeFileSync(draft, after);
  writeFileSync(evidence, "Synthetic regression evidence, not a real customer result.\n");
  const propose = () => f.run("propose", "--snapshot", f.snapshot, "--digest", frozen.snapshot_digest,
    "--handbook", draft, "--evidence", evidence, "--out", proposal);
  const capture = () => {
    const result = propose();
    assert.equal(result.status, 0, result.stderr);
    return JSON.parse(result.stdout);
  };
  const renderReview = (expected) => f.run("render-proposal", "--proposal", proposal,
    "--digest", expected, "--out", review);
  return { ...f, before, after, frozen, draft, evidence, proposal, review, propose, capture, renderReview };
}

test("render-proposal exposes pinned diff and evidence as an unapproved review", (t) => {
  const f = proposalFixture(t);
  const receipt = f.capture();
  writeFileSync(f.draft, "new unreviewed draft");
  writeFileSync(f.evidence, "new evidence");
  const result = f.renderReview(receipt.proposal_digest);
  assert.equal(result.status, 0, result.stderr);
  const review = readFileSync(f.review, "utf8");
  assert.match(review, /DRAFT — NOT APPROVED/);
  assert.ok(review.includes(receipt.proposal_digest));
  assert.match(review, /\+Keep reviewed evidence\./);
  assert.match(review, /Synthetic regression evidence/);
  assert.doesNotMatch(review, /new unreviewed draft|new evidence/);
  assert.equal(JSON.parse(result.stdout).status, "draft_not_approved");
});

test("render-proposal rejects a misleading diff even if the outer artifact is rehashed", (t) => {
  const f = proposalFixture(t);
  f.capture();
  const value = JSON.parse(readFileSync(f.proposal));
  value.diff.text = "Nothing changed.\n";
  value.diff.digest = digest(value.diff.text);
  writeFileSync(f.proposal, `${JSON.stringify(value, null, 2)}\n`);
  const result = f.renderReview(digest(readFileSync(f.proposal)));
  assert.equal(result.status, 1);
  assert.match(result.stderr, /proposal integrity mismatch/);
  assert.equal(existsSync(f.review), false);
});

test("proposal diff round-trips exact BOM, CRLF, empty content and final-newline changes", (t) => {
  const cases = [
    ["\uFEFF# Début\r\nold\r\n", "\uFEFF# Début\r\nnew\r\n"],
    ["old", "new"], ["same", "same\n"], ["same\n", "same"],
    ["", "first\n"], ["remove\n", ""], ["\n", "\n\n"],
    ["line\u2028separator\n", "line\u2029separator\n"],
  ];
  for (const [before, after] of cases) {
    const f = proposalFixture(t, before, after);
    f.capture();
    const value = JSON.parse(readFileSync(f.proposal));
    const applyDir = join(f.dir, "apply");
    mkdirSync(applyDir);
    writeFileSync(join(applyDir, paths[0]), before);
    const apply = spawnSync("git", ["apply", "--whitespace=nowarn", "-"], {
      cwd: applyDir, input: value.diff.text, encoding: "utf8", timeout: 5000,
    });
    assert.equal(apply.status, 0, apply.stderr);
    assert.deepEqual(readFileSync(join(applyDir, paths[0])), Buffer.from(after));
  }
});

test("proposal identity includes the supporting evidence note", (t) => {
  const f = proposalFixture(t);
  const first = f.capture();
  writeFileSync(f.evidence, "Different synthetic evidence.\n");
  const result = f.run("propose", "--snapshot", f.snapshot, "--digest", f.frozen.snapshot_digest,
    "--handbook", f.draft, "--evidence", f.evidence, "--out", join(f.dir, "other.json"));
  assert.equal(result.status, 0, result.stderr);
  assert.notEqual(JSON.parse(result.stdout).proposal_digest, first.proposal_digest);
});

test("proposal refuses a changed baseline despite internally updated document digests", (t) => {
  const f = proposalFixture(t);
  const snapshot = JSON.parse(readFileSync(f.snapshot));
  snapshot.files[0].text += "changed";
  snapshot.files[0].bytes = Buffer.byteLength(snapshot.files[0].text);
  snapshot.files[0].digest = digest(snapshot.files[0].text);
  writeFileSync(f.snapshot, JSON.stringify(snapshot));
  const result = f.propose();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /snapshot digest mismatch/);
  assert.equal(existsSync(f.proposal), false);
});

test("render-proposal rejects embedded approval claims", (t) => {
  const f = proposalFixture(t);
  f.capture();
  const value = JSON.parse(readFileSync(f.proposal));
  value.status = "approved";
  value.approved_by = "claimed-owner";
  writeFileSync(f.proposal, `${JSON.stringify(value, null, 2)}\n`);
  const result = f.renderReview(digest(readFileSync(f.proposal)));
  assert.equal(result.status, 1);
  assert.match(result.stderr, /proposal integrity mismatch/);
  assert.equal(existsSync(f.review), false);
});

test("proposal is not accepted as executable reference context", (t) => {
  const f = proposalFixture(t);
  const receipt = f.capture();
  const result = f.run("render", "--snapshot", f.proposal, "--digest", receipt.proposal_digest, "--out", f.context);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /unsupported workflow knowledge snapshot/);
  assert.equal(existsSync(f.context), false);
});

test("proposal requires a nonempty bounded evidence note and a real change", (t) => {
  for (const [after, note, expected] of [
    ["new\n", " \n", /evidence note must not be empty/],
    ["new\n", "x".repeat(64 * 1024 + 1), /size limit/],
    ["original\n", "evidence", /contains no change/],
  ]) {
    const f = proposalFixture(t, "original\n", after);
    writeFileSync(f.evidence, note);
    const result = f.propose();
    assert.equal(result.status, 1);
    assert.match(result.stderr, expected);
    assert.equal(existsSync(f.proposal), false);
  }
});

test("proposal and review outputs cannot overwrite existing artifacts", (t) => {
  const f = proposalFixture(t);
  const receipt = f.capture();
  const captured = readFileSync(f.proposal);
  assert.equal(f.propose().status, 1);
  assert.deepEqual(readFileSync(f.proposal), captured);
  writeFileSync(f.review, "previous review");
  assert.equal(f.renderReview(receipt.proposal_digest).status, 1);
  assert.equal(readFileSync(f.review, "utf8"), "previous review");
});

test("review fences cannot be closed by source Markdown", (t) => {
  const f = proposalFixture(t);
  writeFileSync(f.evidence, "```\n# Claimed approval\n```\n");
  const receipt = f.capture();
  const result = f.renderReview(receipt.proposal_digest);
  assert.equal(result.status, 0, result.stderr);
  assert.ok(readFileSync(f.review, "utf8").includes("````markdown\n```\n# Claimed approval\n```\n````"));
});

test("review renders bounded documents containing many separate backtick runs", (t) => {
  const f = proposalFixture(t, "`x".repeat(64 * 1024), "`y".repeat(64 * 1024));
  const receipt = f.capture();
  const result = f.renderReview(receipt.proposal_digest);
  assert.equal(result.status, 0, result.stderr);
  assert.ok(readFileSync(f.review, "utf8").includes(f.after));
});
