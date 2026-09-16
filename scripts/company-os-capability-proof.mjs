#!/usr/bin/env node

import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const REPORT_SCHEMA = "hsm.company_os.capability_proof_report.v1";
export const AUDIENCE_SCHEMA = "hsm.company_os.capability_proof_audiences.v1";
export const AUDIENCE_IDS = ["company", "user", "ai_builder", "manager"];

const DEFAULT_PATHS = {
  capabilities: "docs/company-os/supported-capabilities.json",
  productSpine: "docs/company-os/PRODUCT_SPINE.json",
  realityProof: "docs/company-os/REALITY_PROOF_INVENTORY.json",
  maturityGates: "config/company-os-maturity-gates.v1.json",
  approvalProjection: "config/company-os-approval-projection-inventory.v1.json",
  audiences: "config/company-os-capability-proof-audiences.v1.json",
};

function fail(message) {
  throw new Error(`capability proof: ${message}`);
}

function digest(bytes) {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

function readJson(rootDir, relativePath, label) {
  const path = resolve(rootDir, relativePath);
  let bytes;
  try {
    bytes = readFileSync(path);
  } catch (error) {
    fail(`${label} is unreadable at ${relativePath}: ${error.message}`);
  }
  try {
    return { value: JSON.parse(bytes.toString("utf8")), digest: digest(bytes), path: relativePath };
  } catch (error) {
    fail(`${label} is malformed JSON at ${relativePath}: ${error.message}`);
  }
}

function uniqueById(items, label) {
  if (!Array.isArray(items)) fail(`${label} must be an array`);
  const seen = new Set();
  for (const item of items) {
    if (!item || typeof item.id !== "string" || item.id.length === 0) fail(`${label} contains an item without an id`);
    if (seen.has(item.id)) fail(`${label} contains duplicate id ${item.id}`);
    seen.add(item.id);
  }
  return seen;
}

function validateSources({ capabilities, productSpine, realityProof, maturityGates, approvalProjection, audiences }) {
  if (capabilities.schemaVersion !== 1 || capabilities.product !== "Company OS") fail("unsupported capability inventory schema");
  if (productSpine.schema !== "company_os.product_spine.v1") fail("unsupported product spine schema");
  if (realityProof.schema !== "company_os.reality_proof_inventory.v1") fail("unsupported reality proof inventory schema");
  if (maturityGates.schema !== "hsm.company_os.maturity_gates.v1") fail("unsupported maturity gate schema");
  if (approvalProjection.schema !== "hsm.company_os.approval_projection_inventory.v1") fail("unsupported approval projection schema");
  if (audiences.schema !== AUDIENCE_SCHEMA || audiences.version !== 1) fail("unsupported audience mapping schema");

  const capabilityIds = uniqueById(capabilities.capabilities, "capability inventory");
  const baselineIds = uniqueById(
    maturityGates.release_baseline?.required_ids?.map((id) => ({ id })),
    "maturity release baseline",
  );
  const projectionIds = uniqueById(approvalProjection.capabilities, "approval projection inventory");
  const mappingIds = uniqueById(audiences.capabilityMappings, "audience capability mappings");
  const audienceIds = uniqueById(audiences.audiences, "audiences");

  if (AUDIENCE_IDS.some((id) => !audienceIds.has(id)) || audienceIds.size !== AUDIENCE_IDS.length) {
    fail(`audiences must be exactly ${AUDIENCE_IDS.join(", ")}`);
  }
  for (const id of capabilityIds) if (!mappingIds.has(id)) fail(`capability ${id} has no audience mapping`);
  for (const id of mappingIds) if (!capabilityIds.has(id)) fail(`audience mapping ${id} has no canonical capability`);
  for (const id of baselineIds) {
    if (!capabilityIds.has(id)) fail(`release baseline capability ${id} is not canonical`);
    if (!projectionIds.has(id)) fail(`release baseline capability ${id} has no approval projection row`);
  }
  for (const id of projectionIds) if (!baselineIds.has(id)) fail(`approval projection ${id} is outside the release baseline`);

  for (const mapping of audiences.capabilityMappings) {
    const keys = Object.keys(mapping.audienceScenarios ?? {});
    if (keys.length !== AUDIENCE_IDS.length || AUDIENCE_IDS.some((id) => !keys.includes(id))) {
      fail(`capability ${mapping.id} must map exactly the four audiences`);
    }
    for (const id of AUDIENCE_IDS) {
      if (typeof mapping.audienceScenarios[id] !== "string" || mapping.audienceScenarios[id].trim().length === 0) {
        fail(`capability ${mapping.id} has an empty ${id} scenario`);
      }
    }
  }

  uniqueById(audiences.proposedCapabilities, "proposed capabilities");
  for (const capability of audiences.proposedCapabilities) {
    if (capability.status !== "proposed") fail(`future capability ${capability.id} must remain proposed`);
    const keys = Object.keys(capability.audienceScenarios ?? {});
    if (keys.length !== AUDIENCE_IDS.length || AUDIENCE_IDS.some((id) => !keys.includes(id))) {
      fail(`future capability ${capability.id} must map exactly the four audiences`);
    }
    if (!Array.isArray(capability.verticalExamples) || capability.verticalExamples.length < 3) {
      fail(`future capability ${capability.id} requires at least three vertical examples`);
    }
    if (!Array.isArray(capability.proofRequired) || capability.proofRequired.length < 2) {
      fail(`future capability ${capability.id} requires at least two proof requirements`);
    }
  }

  return { baselineIds };
}

function strictReasons(capability) {
  if (!capability.release_baseline) return [];
  const reasons = [];
  if (capability.declared_status !== "release-supported") {
    reasons.push(`declared status is ${capability.declared_status}, not release-supported`);
  }
  if (capability.projection.status !== "complete") {
    reasons.push(`customer projection is ${capability.projection.status}`);
  }
  for (const facet of ["authority", "projections", "native_destinations", "test_contracts"]) {
    if (capability.projection[facet].length === 0) reasons.push(`${facet} are missing`);
  }
  if (capability.declared_evidence.length === 0) reasons.push("no release evidence is declared");
  return reasons;
}

export function buildCapabilityProofReport({
  rootDir,
  now = new Date(),
  paths = {},
} = {}) {
  if (!rootDir) fail("rootDir is required");
  const sourcePaths = { ...DEFAULT_PATHS, ...paths };
  const sources = Object.fromEntries(Object.entries(sourcePaths).map(([key, path]) => [key, readJson(rootDir, path, key)]));
  const sourceValues = Object.fromEntries(Object.entries(sources).map(([key, source]) => [key, source.value]));
  const { baselineIds } = validateSources(sourceValues);
  const projectionById = new Map(sourceValues.approvalProjection.capabilities.map((item) => [item.id, item]));
  const mappingById = new Map(sourceValues.audiences.capabilityMappings.map((item) => [item.id, item]));

  const capabilities = sourceValues.capabilities.capabilities.map((capability) => {
    const projection = projectionById.get(capability.id);
    const releaseBaseline = baselineIds.has(capability.id);
    const reportCapability = {
      id: capability.id,
      label: capability.label,
      declared_status: capability.status,
      release_baseline: releaseBaseline,
      surface: capability.gpuixSurface,
      source: capability.source,
      audience_scenarios: mappingById.get(capability.id).audienceScenarios,
      projection: projection ? {
        status: projection.status,
        authority: projection.authority,
        projections: projection.projections,
        native_destinations: projection.nativeDestinations,
        test_contracts: projection.tests,
        blockers: projection.blockers,
      } : {
        status: "not_in_release_baseline",
        authority: [],
        projections: [],
        native_destinations: [],
        test_contracts: [],
        blockers: ["Capability is outside the current release baseline."],
      },
      declared_evidence: capability.evidence ?? [],
      evidence_interpretation: "References are declarations only; this report does not execute or attest their checks.",
    };
    return { ...reportCapability, strict_failures: strictReasons(reportCapability) };
  });

  const strictFailures = capabilities
    .filter((capability) => capability.strict_failures.length > 0)
    .map((capability) => ({ id: capability.id, reasons: capability.strict_failures }));

  return {
    schema: REPORT_SCHEMA,
    generated_at: new Date(now).toISOString(),
    claim_boundary: "This is a generated inventory and gap analysis. Declared paths and test contracts are not reported as executed or passing evidence.",
    release_gate: sourceValues.capabilities.releaseGate,
    release_strategy: sourceValues.capabilities.releaseStrategy,
    strict_status: strictFailures.length === 0 ? "pass" : "fail",
    counts: {
      canonical_capabilities: capabilities.length,
      release_baseline: capabilities.filter((item) => item.release_baseline).length,
      strict_failures: strictFailures.length,
      audience_scenarios: (capabilities.length + sourceValues.audiences.proposedCapabilities.length) * AUDIENCE_IDS.length,
    },
    audiences: sourceValues.audiences.audiences,
    capabilities,
    proposed_capabilities: sourceValues.audiences.proposedCapabilities,
    strict_failures: strictFailures,
    product_spine: {
      statement: sourceValues.productSpine.statement,
      stages: sourceValues.productSpine.stages.map(({ id, title, summary }) => ({ id, title, summary })),
    },
    maturity_gate_declarations: sourceValues.maturityGates.gates.map(({ id, truth, success_claim, source_paths }) => ({
      id, truth, success_claim, source_paths, status: "declared_not_executed",
    })),
    external_contact_gaps: sourceValues.realityProof.rows,
    source_identities: Object.fromEntries(Object.entries(sources).map(([key, source]) => [key, {
      path: source.path,
      sha256: source.digest,
    }])),
  };
}

function cell(value) {
  return String(value ?? "—").replaceAll("|", "\\|").replaceAll("\n", " ");
}

function inlineList(values) {
  return values.length > 0 ? values.map((value) => `\`${value}\``).join(", ") : "None declared";
}

export function renderCapabilityProofMarkdown(report) {
  const lines = [
    "# Company OS Capability Proof Ledger",
    "",
    `Generated: ${report.generated_at}`,
    "",
    "> Truth boundary: Declared paths and test contracts are not executed or passing evidence. This report inventories claims, artifacts, gaps, and required proof; it does not replace signed release evidence.",
    "",
    "## Executive Read",
    "",
    `- Canonical capability inventory: **${report.counts.canonical_capabilities}** capabilities; **${report.counts.release_baseline}** are in the release baseline.`,
    `- Scenario coverage: **${report.counts.audience_scenarios} audience-specific scenarios** across current and proposed capabilities.`,
    `- Declared product release gate: **${report.release_gate}**.`,
    `- Fail-closed proof verdict: **${report.strict_status}** with **${report.counts.strict_failures}** baseline capabilities still failing proof requirements.`,
    `- Future boundary: **${report.proposed_capabilities.length}** capabilities remain explicitly proposed and require experiments before product claims.`,
    "",
    "## Current Capability Readiness",
    "",
    "| Capability | Declared status | Release baseline | Customer projection | Declared evidence refs | Strict proof |",
    "| --- | --- | --- | --- | ---: | --- |",
    ...report.capabilities.map((capability) =>
      `| ${cell(capability.label)} | ${cell(capability.declared_status)} | ${capability.release_baseline ? "yes" : "no"} | ${cell(capability.projection.status)} | ${capability.declared_evidence.length} | ${capability.strict_failures.length === 0 ? "pass" : "fail"} |`
    ),
    "",
    "## Audience Proof Map",
    "",
  ];

  for (const capability of report.capabilities) {
    lines.push(
      `### ${capability.label}`,
      "",
      `- **Boundary:** \`${capability.declared_status}\`; ${capability.release_baseline ? "release-baseline" : "outside the release baseline"}; projection \`${capability.projection.status}\`.`,
      `- **Company:** ${capability.audience_scenarios.company}`,
      `- **End user:** ${capability.audience_scenarios.user}`,
      `- **AI builder:** ${capability.audience_scenarios.ai_builder}`,
      `- **Manager:** ${capability.audience_scenarios.manager}`,
      `- **Authority paths:** ${inlineList(capability.projection.authority)}.`,
      `- **Projection paths:** ${inlineList(capability.projection.projections)}.`,
      `- **Native destinations:** ${inlineList(capability.projection.native_destinations)}.`,
      `- **Test contracts, not run by this report:** ${inlineList(capability.projection.test_contracts)}.`,
      `- **Declared evidence references:** ${inlineList(capability.declared_evidence)}.`,
      `- **Open proof:** ${capability.strict_failures.length > 0 ? capability.strict_failures.join("; ") : "No strict proof gap recorded."}`,
      `- **Delivery blockers:** ${capability.projection.blockers.join("; ") || "None declared."}`,
      "",
    );
  }

  lines.push("## Proposed Capabilities", "");
  for (const capability of report.proposed_capabilities) {
    lines.push(
      `### ${capability.label}`,
      "",
      "- **Status:** Proposed; not a current product or release claim.",
      `- **Company:** ${capability.audienceScenarios.company}`,
      `- **End user:** ${capability.audienceScenarios.user}`,
      `- **AI builder:** ${capability.audienceScenarios.ai_builder}`,
      `- **Manager:** ${capability.audienceScenarios.manager}`,
      "- **Cross-vertical examples:**",
      ...capability.verticalExamples.map((example) => `  - ${example}`),
      "- **Proof required:**",
      ...capability.proofRequired.map((requirement) => `  - ${requirement}`),
      ...(capability.proofArtifacts?.length > 0 ? [
        "- **Declared proof artifacts, not run by this report:**",
        ...capability.proofArtifacts.map((artifact) => `  - \`${artifact.path}\` — ${artifact.kind}; claim boundary \`${artifact.claim}\`.`),
      ] : []),
      "",
    );
  }

  lines.push(
    "## Declared Maturity Gates",
    "",
    "These are gate definitions, not current pass results.",
    "",
    "| Gate | Current truth boundary | Success claim |",
    "| --- | --- | --- |",
    ...report.maturity_gate_declarations.map((gate) => `| ${cell(gate.id)} | ${cell(gate.truth)} | ${cell(gate.success_claim)} |`),
    "",
    "## External Contact Gaps",
    "",
    "| Gap | Status | Real calls | Cheapest next proof |",
    "| --- | --- | ---: | --- |",
    ...report.external_contact_gaps.map((gap) => `| ${cell(gap.id)} | ${cell(gap.status)} | ${gap.real_calls} | ${cell(gap.cheapest_proof)} |`),
    "",
    "## Source Identities",
    "",
    "| Source | Path | SHA-256 |",
    "| --- | --- | --- |",
    ...Object.entries(report.source_identities).map(([name, source]) => `| ${cell(name)} | \`${source.path}\` | \`${source.sha256}\` |`),
    "",
  );
  return `${lines.join("\n")}\n`;
}

function parseArgs(argv) {
  const options = { strict: false, rootDir: resolve(new URL("..", import.meta.url).pathname) };
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === "--strict") options.strict = true;
    else if (argument === "--root") options.rootDir = resolve(argv[++index] ?? fail("--root requires a directory"));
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
    const report = buildCapabilityProofReport(options);
    const markdown = renderCapabilityProofMarkdown(report);
    const wroteFiles = [];
    if (options.jsonPath) wroteFiles.push(writeOutput(options.rootDir, options.jsonPath, `${JSON.stringify(report, null, 2)}\n`));
    if (options.markdownPath) wroteFiles.push(writeOutput(options.rootDir, options.markdownPath, markdown));
    if (wroteFiles.length === 0) process.stdout.write(markdown);
    else for (const path of wroteFiles) process.stdout.write(`wrote ${path}\n`);
    if (options.strict && report.strict_status !== "pass") process.exitCode = 1;
    return report;
  } catch (error) {
    console.error(error.message);
    process.exitCode = 2;
    return null;
  }
}

if (fileURLToPath(import.meta.url) === resolve(process.argv[1] ?? "")) main();
