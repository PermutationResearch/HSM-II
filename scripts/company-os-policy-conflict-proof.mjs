#!/usr/bin/env node

import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const RULE_FENCE = "```company-os-policy";
const EFFECT_TYPES = new Set(["require_action", "forbid_action", "set_range"]);
const RULE_KEYS = new Set(["id", "subject", "effect", "when", "overrides", "statement"]);
const DEFAULT_MANIFEST = "fixtures/company-os-policy-conflict-proof/manifest.v1.json";
const ENGINE_PATH = "scripts/company-os-policy-conflict-proof.mjs";

function fail(message) {
  throw new Error(`policy conflict proof: ${message}`);
}

function requireString(value, label) {
  if (typeof value !== "string" || value.trim().length === 0) fail(`${label} must be a non-empty string`);
  return value;
}

function sha256(bytes) {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

function readBounded(path, label, maximumBytes) {
  let bytes;
  try {
    bytes = readFileSync(path);
  } catch (error) {
    fail(`${label} is unreadable: ${error.message}`);
  }
  if (bytes.length > maximumBytes) fail(`${label} exceeds ${maximumBytes} bytes`);
  return bytes;
}

function readJson(path, label, maximumBytes = 1024 * 1024) {
  const bytes = readBounded(path, label, maximumBytes);
  try {
    return { value: JSON.parse(bytes.toString("utf8")), bytes };
  } catch (error) {
    fail(`${label} is malformed JSON: ${error.message}`);
  }
}

function uniqueStrings(values, label) {
  if (!Array.isArray(values) || values.some((value) => typeof value !== "string" || value.length === 0)) {
    fail(`${label} must contain strings`);
  }
  if (new Set(values).size !== values.length) fail(`${label} contains duplicates`);
  return new Set(values);
}

function normalizeConditions(value, label) {
  if (value === undefined) return {};
  if (!value || typeof value !== "object" || Array.isArray(value)) fail(`${label} must be an object`);
  return Object.fromEntries(Object.entries(value).map(([key, raw]) => {
    const values = Array.isArray(raw) ? raw : [raw];
    if (values.length === 0 || values.some((item) => typeof item !== "string" || item.length === 0)) {
      fail(`${label}.${key} must contain non-empty strings`);
    }
    return [key, [...new Set(values)].sort()];
  }));
}

function validateRule(raw, citation) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) fail(`${citation.path}:${citation.line_start} clause must be an object`);
  const unexpected = Object.keys(raw).filter((key) => !RULE_KEYS.has(key));
  if (unexpected.length > 0) fail(`${citation.path}:${citation.line_start} clause has unknown fields: ${unexpected.join(", ")}`);
  const id = requireString(raw.id, `${citation.path}:${citation.line_start} id`);
  const subject = requireString(raw.subject, `${citation.path}:${citation.line_start} subject`);
  const statement = requireString(raw.statement, `${citation.path}:${citation.line_start} statement`);
  if (!raw.effect || typeof raw.effect !== "object" || Array.isArray(raw.effect)) fail(`${citation.path}:${citation.line_start} effect must be an object`);
  if (!EFFECT_TYPES.has(raw.effect.type)) fail(`${citation.path}:${citation.line_start} effect.type is unsupported`);
  const effectKeys = Object.keys(raw.effect);
  let effect;
  if (raw.effect.type === "set_range") {
    if (effectKeys.length !== 4 || !effectKeys.includes("property") || !effectKeys.includes("min") || !effectKeys.includes("max")) {
      fail(`${citation.path}:${citation.line_start} range effect must contain exactly type, property, min, and max`);
    }
    if (!Number.isFinite(raw.effect.min) || !Number.isFinite(raw.effect.max) || raw.effect.min > raw.effect.max) {
      fail(`${citation.path}:${citation.line_start} range effect requires finite min <= max`);
    }
    effect = {
      type: raw.effect.type,
      property: requireString(raw.effect.property, `${citation.path}:${citation.line_start} effect.property`),
      min: raw.effect.min,
      max: raw.effect.max,
    };
  } else {
    if (effectKeys.length !== 2 || !effectKeys.includes("type") || !effectKeys.includes("action")) {
      fail(`${citation.path}:${citation.line_start} action effect must contain exactly type and action`);
    }
    effect = {
      type: raw.effect.type,
      action: requireString(raw.effect.action, `${citation.path}:${citation.line_start} effect.action`),
    };
  }
  const overrides = raw.overrides ?? [];
  if (!Array.isArray(overrides) || overrides.some((value) => typeof value !== "string" || value.length === 0)) {
    fail(`${citation.path}:${citation.line_start} overrides must contain rule ids`);
  }
  return {
    id,
    subject,
    statement,
    effect,
    when: normalizeConditions(raw.when, `${citation.path}:${citation.line_start} when`),
    overrides: [...new Set(overrides)],
    citation,
  };
}

function parseProcedure(document) {
  requireString(document?.path, "document path");
  if (typeof document?.markdown !== "string") fail(`${document?.path ?? "document"} Markdown must be a string`);
  const lines = document.markdown.split("\n");
  const rules = [];
  for (let index = 0; index < lines.length; index += 1) {
    if (lines[index].trim() !== RULE_FENCE) continue;
    const fenceIndex = index;
    const body = [];
    index += 1;
    while (index < lines.length && lines[index].trim() !== "```") {
      body.push(lines[index]);
      index += 1;
    }
    if (index >= lines.length) fail(`${document.path}:${fenceIndex + 1} policy fence is not closed`);
    const citation = { path: document.path, line_start: fenceIndex + 1, line_end: index + 1 };
    let raw;
    try {
      raw = JSON.parse(body.join("\n"));
    } catch (error) {
      fail(`${document.path}:${fenceIndex + 1} policy clause is malformed JSON: ${error.message}`);
    }
    rules.push(validateRule(raw, citation));
  }
  if (rules.length === 0) fail(`${document.path} contains no ${RULE_FENCE} clauses`);
  const ids = new Set();
  for (const rule of rules) {
    if (ids.has(rule.id)) fail(`${document.path} contains duplicate rule id ${rule.id}`);
    ids.add(rule.id);
  }
  return rules;
}

function conditionsOverlap(left, right) {
  for (const key of new Set([...Object.keys(left), ...Object.keys(right)])) {
    if (!left[key] || !right[key]) continue;
    if (!left[key].some((value) => right[key].includes(value))) return false;
  }
  return true;
}

function actionConflict(left, right) {
  if (left.effect.type === "set_range" || right.effect.type === "set_range") return null;
  if (left.subject !== right.subject || left.effect.action !== right.effect.action) return null;
  if (!conditionsOverlap(left.when, right.when)) return null;
  const types = new Set([left.effect.type, right.effect.type]);
  return types.has("require_action") && types.has("forbid_action")
    ? "required_and_forbidden_action"
    : null;
}

function rangeConflict(left, right) {
  if (left.effect.type !== "set_range" || right.effect.type !== "set_range") return null;
  if (left.subject !== right.subject || left.effect.property !== right.effect.property) return null;
  if (!conditionsOverlap(left.when, right.when)) return null;
  return left.effect.max < right.effect.min || right.effect.max < left.effect.min
    ? "disjoint_required_ranges"
    : null;
}

export function analyzeProcedurePair({ left, right }) {
  const leftRules = parseProcedure(left);
  const rightRules = parseProcedure(right);
  const allIds = new Set(leftRules.map((rule) => rule.id));
  for (const rule of rightRules) {
    if (allIds.has(rule.id)) fail(`rule id ${rule.id} occurs in both procedures`);
    allIds.add(rule.id);
  }

  const conflicts = [];
  const resolvedOverlaps = [];
  for (const leftRule of leftRules) {
    for (const rightRule of rightRules) {
      const kind = actionConflict(leftRule, rightRule) ?? rangeConflict(leftRule, rightRule);
      if (!kind) continue;
      if (leftRule.overrides.includes(rightRule.id) || rightRule.overrides.includes(leftRule.id)) {
        resolvedOverlaps.push({
          left_rule_id: leftRule.id,
          right_rule_id: rightRule.id,
          resolution: "explicit_override",
        });
        continue;
      }
      conflicts.push({
        left_rule_id: leftRule.id,
        right_rule_id: rightRule.id,
        subject: leftRule.subject,
        kind,
        reason: `The same action is both required and forbidden under overlapping conditions.`,
        citations: [leftRule.citation, rightRule.citation],
        statements: [leftRule.statement, rightRule.statement],
      });
    }
  }
  return { conflicts, resolved_overlaps: resolvedOverlaps };
}

function pairKey(conflict) {
  return `${conflict.left_rule_id}::${conflict.right_rule_id}`;
}

function ratio(numerator, denominator) {
  return denominator === 0 ? 0 : numerator / denominator;
}

function proposalFor(caseId, conflict, sourceDigests) {
  const identity = sha256(JSON.stringify({
    case_id: caseId,
    conflict: pairKey(conflict),
    sources: sourceDigests,
  }));
  return {
    id: identity,
    case_id: caseId,
    conflict: pairKey(conflict),
    status: "draft_not_approved",
    authority: "none",
    recommendation: "A human owner must reconcile the cited clauses and submit any exact handbook change through the existing proposal, decision, and publication path.",
    citations: conflict.citations,
    source_digests: sourceDigests,
  };
}

function validateManifest(manifest) {
  if (manifest?.schema !== "hsm.company_os.policy_conflict_proof_pack.v1" || manifest.version !== 1) {
    fail("unsupported proof-pack schema");
  }
  if (!Array.isArray(manifest.cases) || manifest.cases.length === 0) fail("proof pack requires cases");
  const caseIds = manifest.cases.map((item) => requireString(item.id, "case id"));
  if (new Set(caseIds).size !== caseIds.length) fail("proof pack contains duplicate case ids");
  for (const item of manifest.cases) {
    requireString(item.vertical, `${item.id}.vertical`);
    requireString(item.leftPath, `${item.id}.leftPath`);
    requireString(item.rightPath, `${item.id}.rightPath`);
    if (!Array.isArray(item.expectedConflicts) || item.expectedConflicts.length === 0) {
      fail(`${item.id} requires expected conflicts`);
    }
    for (const conflict of item.expectedConflicts) {
      requireString(conflict?.pair, `${item.id} expected pair`);
      if (!new Set(["critical", "high"]).has(conflict?.severity)) {
        fail(`${item.id} has unsupported severity ${conflict?.severity}`);
      }
    }
    uniqueStrings(item.protectedNonConflicts, `${item.id}.protectedNonConflicts`);
  }
  const rule = manifest.decisionRule;
  for (const key of ["minimumPrecision", "minimumRecall", "minimumCriticalRecall"]) {
    if (!Number.isFinite(rule?.[key]) || rule[key] < 0 || rule[key] > 1) fail(`decisionRule.${key} must be between zero and one`);
  }
  uniqueStrings(rule.requiredVerticals, "decisionRule.requiredVerticals");
}

export function buildPolicyConflictProofReport({
  rootDir,
  manifestPath = DEFAULT_MANIFEST,
  now = new Date(),
} = {}) {
  if (!rootDir) fail("rootDir is required");
  const resolvedManifestPath = resolve(rootDir, manifestPath);
  const manifestSource = readJson(resolvedManifestPath, "proof pack");
  const manifest = manifestSource.value;
  validateManifest(manifest);
  const engineBytes = readBounded(resolve(rootDir, ENGINE_PATH), "policy conflict engine", 512 * 1024);
  const engineDigest = sha256(engineBytes);
  const manifestDigest = sha256(manifestSource.bytes);
  const cases = [];
  const sourceIdentities = {
    engine: { path: ENGINE_PATH, sha256: engineDigest },
    manifest: { path: manifestPath, sha256: manifestDigest },
  };
  const proposals = [];
  let expectedCount = 0;
  let detectedCount = 0;
  let truePositives = 0;
  let falsePositives = 0;
  let falseNegatives = 0;
  let protectedCount = 0;
  let protectedViolations = 0;
  let criticalExpected = 0;
  let criticalDetected = 0;

  for (const item of manifest.cases) {
    const vertical = requireString(item.vertical, `${item.id}.vertical`);
    const leftPath = requireString(item.leftPath, `${item.id}.leftPath`);
    const rightPath = requireString(item.rightPath, `${item.id}.rightPath`);
    const leftBytes = readBounded(resolve(rootDir, leftPath), `${item.id} left procedure`, 128 * 1024);
    const rightBytes = readBounded(resolve(rootDir, rightPath), `${item.id} right procedure`, 128 * 1024);
    const leftDigest = sha256(leftBytes);
    const rightDigest = sha256(rightBytes);
    sourceIdentities[`${item.id}:left`] = { path: leftPath, sha256: leftDigest };
    sourceIdentities[`${item.id}:right`] = { path: rightPath, sha256: rightDigest };
    const analysis = analyzeProcedurePair({
      left: { path: leftPath, markdown: leftBytes.toString("utf8") },
      right: { path: rightPath, markdown: rightBytes.toString("utf8") },
    });
    if (!Array.isArray(item.expectedConflicts) || item.expectedConflicts.length === 0) fail(`${item.id} requires expected conflicts`);
    const expectedPairs = item.expectedConflicts.map((entry) => requireString(entry.pair, `${item.id} expected pair`));
    const expected = uniqueStrings(expectedPairs, `${item.id}.expectedConflicts`);
    const critical = new Set(item.expectedConflicts
      .filter((entry) => entry.severity === "critical")
      .map((entry) => entry.pair));
    const protectedPairs = uniqueStrings(item.protectedNonConflicts, `${item.id}.protectedNonConflicts`);
    for (const pair of expected) if (protectedPairs.has(pair)) fail(`${item.id} labels ${pair} as both conflict and protected`);
    const detectedPairs = new Set(analysis.conflicts.map(pairKey));
    const unexpected = [...detectedPairs].filter((pair) => !expected.has(pair)).sort();
    const missed = [...expected].filter((pair) => !detectedPairs.has(pair)).sort();
    const violated = [...protectedPairs].filter((pair) => detectedPairs.has(pair)).sort();
    const matched = [...expected].filter((pair) => detectedPairs.has(pair));
    expectedCount += expected.size;
    detectedCount += detectedPairs.size;
    truePositives += matched.length;
    falsePositives += unexpected.length;
    falseNegatives += missed.length;
    protectedCount += protectedPairs.size;
    protectedViolations += violated.length;
    criticalExpected += critical.size;
    criticalDetected += [...critical].filter((pair) => detectedPairs.has(pair)).length;
    proposals.push(...analysis.conflicts.map((conflict) => proposalFor(
      item.id,
      conflict,
      { engine: engineDigest, manifest: manifestDigest, left: leftDigest, right: rightDigest },
    )));
    cases.push({
      id: item.id,
      vertical,
      status: unexpected.length === 0 && missed.length === 0 && violated.length === 0 ? "pass" : "fail",
      expected_conflicts: [...expected],
      detected_conflicts: [...detectedPairs],
      protected_non_conflicts: [...protectedPairs],
      false_positives: unexpected,
      false_negatives: missed,
      protected_non_conflict_violations: violated,
      conflicts: analysis.conflicts,
      resolved_overlaps: analysis.resolved_overlaps,
    });
  }

  const verticals = [...new Set(cases.map((item) => item.vertical))].sort();
  const metrics = {
    precision: ratio(truePositives, detectedCount),
    recall: ratio(truePositives, expectedCount),
    critical_recall: ratio(criticalDetected, criticalExpected),
  };
  const missingVerticals = manifest.decisionRule.requiredVerticals.filter((vertical) => !verticals.includes(vertical));
  const decisionFailures = [];
  if (metrics.precision < manifest.decisionRule.minimumPrecision) decisionFailures.push("precision is below the decision threshold");
  if (metrics.recall < manifest.decisionRule.minimumRecall) decisionFailures.push("recall is below the decision threshold");
  if (metrics.critical_recall < manifest.decisionRule.minimumCriticalRecall) decisionFailures.push("critical recall is below the decision threshold");
  if (protectedViolations > 0) decisionFailures.push("a protected non-conflict was reported as a conflict");
  if (missingVerticals.length > 0) decisionFailures.push(`required verticals are missing: ${missingVerticals.join(", ")}`);

  return {
    schema: "hsm.company_os.policy_conflict_proof_report.v1",
    generated_at: new Date(now).toISOString(),
    status: decisionFailures.length === 0 ? "pass" : "fail",
    claim_boundary: manifest.claimBoundary,
    engine_contract: "Structured company-os-policy JSON clauses embedded in Markdown; arbitrary prose is not interpreted.",
    authority_boundary: "Analysis and control proposals are inert. Only the existing authenticated handbook proposal, decision, and publication path can change authoritative knowledge.",
    verticals,
    decision_rule: manifest.decisionRule,
    decision_failures: decisionFailures,
    counts: {
      cases: cases.length,
      expected_conflicts: expectedCount,
      detected_conflicts: detectedCount,
      true_positives: truePositives,
      false_positives: falsePositives,
      false_negatives: falseNegatives,
      protected_non_conflicts: protectedCount,
      protected_non_conflict_violations: protectedViolations,
      draft_control_proposals: proposals.length,
    },
    metrics,
    cases,
    control_proposals: proposals,
    source_identities: sourceIdentities,
  };
}

function cell(value) {
  return String(value ?? "—").replaceAll("|", "\\|").replaceAll("\n", " ");
}

export function renderPolicyConflictProofMarkdown(report) {
  const lines = [
    "# Company OS Policy Conflict Proof",
    "",
    `Generated: ${report.generated_at}`,
    "",
    `> Claim boundary: ${report.claim_boundary}`,
    "",
    `> Engine boundary: ${report.engine_contract}`,
    "",
    `> Authority boundary: ${report.authority_boundary} Every control proposal is a draft—not approved, published, or authoritative.`,
    "",
    "## Decision",
    "",
    `- Synthetic proof status: **${report.status}**.`,
    `- Coverage: **${report.verticals.length} verticals**, **${report.counts.expected_conflicts} expected conflicts**, and **${report.counts.protected_non_conflicts} protected non-conflicts**.`,
    `- Precision: **${report.metrics.precision.toFixed(3)}**; recall: **${report.metrics.recall.toFixed(3)}**; critical recall: **${report.metrics.critical_recall.toFixed(3)}**.`,
    `- Inert outputs: **${report.counts.draft_control_proposals}** draft control proposals with no authority.`,
    `- Decision failures: ${report.decision_failures.join("; ") || "none"}.`,
    "",
    "## Case Results",
    "",
    "| Case | Vertical | Status | Expected | Detected | False positive | False negative | Protected violations |",
    "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |",
    ...report.cases.map((item) =>
      `| ${cell(item.id)} | ${cell(item.vertical)} | ${item.status} | ${item.expected_conflicts.length} | ${item.detected_conflicts.length} | ${item.false_positives.length} | ${item.false_negatives.length} | ${item.protected_non_conflict_violations.length} |`
    ),
    "",
    "## Detected Conflicts",
    "",
  ];

  for (const item of report.cases) {
    lines.push(`### ${item.id}`, "");
    for (const conflict of item.conflicts) {
      lines.push(
        `- **${pairKey(conflict)}** — \`${conflict.kind}\`: ${conflict.reason}`,
        `  - ${conflict.citations[0].path}:${conflict.citations[0].line_start} — ${conflict.statements[0]}`,
        `  - ${conflict.citations[1].path}:${conflict.citations[1].line_start} — ${conflict.statements[1]}`,
      );
    }
    if (item.resolved_overlaps.length > 0) {
      lines.push(`- Explicitly resolved overlaps: ${item.resolved_overlaps.map((entry) => `${entry.left_rule_id}::${entry.right_rule_id}`).join(", ")}.`);
    }
    lines.push("");
  }

  lines.push(
    "## Draft Control Proposals",
    "",
    "These records recommend human review only. They cannot submit, approve, publish, revoke, or execute a handbook revision.",
    "",
    "| Proposal | Case | Conflict | Status | Authority |",
    "| --- | --- | --- | --- | --- |",
    ...report.control_proposals.map((proposal) =>
      `| \`${proposal.id}\` | ${cell(proposal.case_id)} | ${cell(proposal.conflict)} | ${proposal.status} | ${proposal.authority} |`
    ),
    "",
    "## Source Identities",
    "",
    "| Source | Path | SHA-256 |",
    "| --- | --- | --- |",
    ...Object.entries(report.source_identities).map(([name, source]) =>
      `| ${cell(name)} | \`${source.path}\` | \`${source.sha256}\` |`
    ),
    "",
  );
  return `${lines.join("\n")}\n`;
}

function parseArgs(argv) {
  const options = {
    rootDir: resolve(new URL("..", import.meta.url).pathname),
    strict: false,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === "--strict") options.strict = true;
    else if (argument === "--root") options.rootDir = resolve(argv[++index] ?? fail("--root requires a directory"));
    else if (argument === "--manifest") options.manifestPath = argv[++index] ?? fail("--manifest requires a file");
    else if (argument === "--json") options.jsonPath = argv[++index] ?? fail("--json requires a file");
    else if (argument === "--markdown") options.markdownPath = argv[++index] ?? fail("--markdown requires a file");
    else if (argument === "--now") options.now = new Date(argv[++index] ?? fail("--now requires an RFC3339 timestamp"));
    else fail(`unknown argument ${argument}`);
  }
  if (options.now && Number.isNaN(options.now.getTime())) fail("--now must be a valid RFC3339 timestamp");
  return options;
}

function writeOutput(rootDir, outputPath, bytes) {
  const path = resolve(rootDir, outputPath);
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, bytes);
  return path;
}

export function main(argv = process.argv.slice(2)) {
  try {
    const options = parseArgs(argv);
    const report = buildPolicyConflictProofReport(options);
    const markdown = renderPolicyConflictProofMarkdown(report);
    const outputs = [];
    if (options.jsonPath) outputs.push(writeOutput(options.rootDir, options.jsonPath, `${JSON.stringify(report, null, 2)}\n`));
    if (options.markdownPath) outputs.push(writeOutput(options.rootDir, options.markdownPath, markdown));
    if (outputs.length === 0) process.stdout.write(markdown);
    else for (const path of outputs) process.stdout.write(`wrote ${path}\n`);
    if (options.strict && report.status !== "pass") process.exitCode = 1;
    return report;
  } catch (error) {
    console.error(error.message);
    process.exitCode = 2;
    return null;
  }
}

if (fileURLToPath(import.meta.url) === resolve(process.argv[1] ?? "")) main();
