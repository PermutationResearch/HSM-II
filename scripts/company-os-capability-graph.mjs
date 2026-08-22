#!/usr/bin/env node

/**
 * Source-derived capability seam graph.
 *
 * This is intentionally a diagnostic generator, not a runtime registry. It
 * scans the checked-in Rust/TypeScript/JavaScript source for the small set of
 * canonical seams that already own execution, tool, event, projection, and
 * artifact behavior. The generated graph is advisory; Company OS policy,
 * receipts, and PostgreSQL remain authoritative.
 */

import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";

const SCHEMA = "hsm.company_os.capability_graph.v1";

const SEAM_DEFINITIONS = [
  {
    interface: "TurnExecutor",
    declaration: "crates/hsm-agent-core/src/agent.rs",
    authority_class: "kernel_lifecycle",
    effect_class: "model_and_tool_execution",
    transport: "Rust trait / async executor",
    providerPattern: /impl(?:<[^>]+>)?\s+TurnExecutor\s+for\s+([^\s{]+)/g,
    consumerPattern: /\bTurnExecutor\b/g,
  },
  {
    interface: "Executor",
    declaration: "crates/hsm-agent-runtime/src/lib.rs",
    authority_class: "runtime_lifecycle",
    effect_class: "execution_control",
    transport: "Rust trait / boxed future",
    providerPattern: /impl(?:<[^>]+>)?\s+Executor\s+for\s+([^\s{]+)/g,
    consumerPattern: /\bExecutor\b/g,
  },
  {
    interface: "ToolExecutionJournal",
    declaration: "crates/hsm-agent-transport/src/executor.rs",
    authority_class: "durable_recovery",
    effect_class: "tool_effect_admission",
    transport: "Rust async trait",
    providerPattern: /impl(?:<[^>]+>)?\s+ToolExecutionJournal\s+for\s+([^\s{]+)/g,
    consumerPattern: /\bToolExecutionJournal\b|\.tool_journal\s*\(/g,
  },
  {
    interface: "SpillStore",
    declaration: "crates/hsm-agent-transport/src/spill.rs",
    authority_class: "artifact_persistence",
    effect_class: "tool_result_persistence",
    transport: "Rust synchronous store boundary",
    providerPattern: /impl(?:<[^>]+>)?\s+SpillStore\s+for\s+([^\s{]+)/g,
    consumerPattern: /\bSpillStore\b|\.spill_store\s*\(/g,
  },
  {
    interface: "Projection",
    declaration: "crates/hsm-agent-runtime/src/diagnostics.rs",
    authority_class: "read_model_projection",
    effect_class: "derived_read_only_state",
    transport: "Rust pure reducer",
    providerPattern: /impl(?:<[^>]+>)?\s+Projection\s+for\s+([^\s{]+)/g,
    consumerPattern: /\bProjection\b|fold_projection\s*\(/g,
  },
  {
    interface: "EventSink",
    declaration: "crates/hsm-agent-core/src/events.rs",
    authority_class: "append_only_event_emission",
    effect_class: "observability",
    transport: "Rust ordered event channel",
    providerPattern: /EventSink::channel\s*\(/g,
    consumerPattern: /\bEventSink\b|\.emit(?:_lifecycle)?\s*\(/g,
  },
];

const IGNORED_DIRS = new Set([
  ".git",
  "target",
  "node_modules",
  ".next",
  ".turbo",
  "dist",
  "build",
  "vendor",
  "third_party",
]);

function sourceFiles(root) {
  const files = [];
  const visit = (directory) => {
    if (!existsSync(directory)) return;
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      if (entry.name.startsWith(".") && entry.name !== ".agents") continue;
      if (entry.isDirectory()) {
        if (!IGNORED_DIRS.has(entry.name)) visit(join(directory, entry.name));
        continue;
      }
      if (/\.(rs|ts|tsx|js|mjs|json)$/.test(entry.name)) files.push(join(directory, entry.name));
    }
  };
  for (const directory of ["src", "crates", "services", "scripts"]) visit(join(root, directory));
  return files.sort();
}

function digest(value) {
  return `sha256:${createHash("sha256").update(value).digest("hex")}`;
}

function relativePath(root, path) {
  return relative(root, path).split("\\").join("/");
}

function matches(pattern, text) {
  pattern.lastIndex = 0;
  return [...text.matchAll(pattern)];
}

function providerRows(root, definition, path, text) {
  const rows = [];
  for (const match of matches(definition.providerPattern, text)) {
    rows.push({
      symbol: match[1] || definition.interface,
      path: relativePath(root, path),
      evidence: match[0].trim(),
    });
  }
  return rows;
}

function consumerRows(root, definition, path, text) {
  const relativeFile = relativePath(root, path);
  const consumerMatches = matches(definition.consumerPattern, text);
  if (!consumerMatches.length) return [];
  // A declaration, an implementation, or a provider constructor is not a
  // consumer merely because it contains the interface name. This matters for
  // same-file implementations such as RunSummaryProjection in diagnostics.rs.
  const candidate = consumerMatches.find((match) => {
    const lineStart = text.lastIndexOf("\n", match.index) + 1;
    const lineEnd = text.indexOf("\n", match.index);
    const line = text.slice(lineStart, lineEnd === -1 ? text.length : lineEnd);
    if (new RegExp(`\\btrait\\s+${definition.interface}\\b`).test(line)) return false;
    if (new RegExp(`\\bimpl(?:<[^>]+>)?\\s+${definition.interface}\\s+for\\b`).test(line)) return false;
    if (definition.interface === "EventSink" && /EventSink::channel\s*\(/.test(line)) return false;
    return true;
  });
  if (!candidate) return [];
  return [{
    symbol: `${definition.interface} consumer`,
    path: relativeFile,
    evidence: candidate[0].trim(),
  }];
}

const PUBLIC_TRAIT_PATTERN = /\bpub(?:\([^)]*\))?\s+trait\s+([A-Za-z_][A-Za-z0-9_]*)/g;

function undocumentedInterfaceRows(root, contents) {
  const documented = new Set(SEAM_DEFINITIONS.map((definition) => definition.interface));
  const rows = [];
  for (const { path, text } of contents) {
    for (const match of matches(PUBLIC_TRAIT_PATTERN, text)) {
      const interfaceName = match[1];
      if (documented.has(interfaceName)) continue;
      const lineStart = text.lastIndexOf("\n", match.index) + 1;
      const lineEnd = text.indexOf("\n", match.index);
      rows.push({
        interface: interfaceName,
        path: relativePath(root, path),
        evidence: text.slice(lineStart, lineEnd === -1 ? text.length : lineEnd).trim(),
        reason: "public trait is not present in the canonical seam catalog",
      });
    }
  }
  return rows.sort((a, b) => `${a.path}:${a.interface}`.localeCompare(`${b.path}:${b.interface}`));
}

export function generateCapabilityGraph(inputRoot = process.cwd()) {
  const root = resolve(inputRoot);
  const files = sourceFiles(root);
  const contents = files.map((path) => ({ path, text: readFileSync(path, "utf8") }));
  const seams = SEAM_DEFINITIONS.map((definition) => {
    const providers = contents.flatMap(({ path, text }) => providerRows(root, definition, path, text));
    const consumers = contents.flatMap(({ path, text }) => consumerRows(root, definition, path, text));
    const unique = (rows) => rows.filter((row, index, all) =>
      all.findIndex((candidate) => candidate.path === row.path && candidate.symbol === row.symbol) === index);
    const sourceFilesForSeam = [...new Set([
      definition.declaration,
      ...providers.map((row) => row.path),
      ...consumers.map((row) => row.path),
    ])].sort();
    return {
      interface: definition.interface,
      authority_class: definition.authority_class,
      effect_class: definition.effect_class,
      transport: definition.transport,
      declaration: definition.declaration,
      source_files: sourceFilesForSeam,
      providers: unique(providers).sort((a, b) => `${a.path}:${a.symbol}`.localeCompare(`${b.path}:${b.symbol}`)),
      consumers: unique(consumers).sort((a, b) => `${a.path}:${a.symbol}`.localeCompare(`${b.path}:${b.symbol}`)),
    };
  });
  const providerWithoutConsumers = seams
    .filter((seam) => seam.providers.length && !seam.consumers.length)
    .map((seam) => seam.interface);
  const duplicateProviderInterfaces = seams
    .filter((seam) => seam.providers.length > 1)
    .map((seam) => ({ interface: seam.interface, provider_count: seam.providers.length }));
  const sourceRevision = digest(contents.map(({ path, text }) => `${relativePath(root, path)}\0${text}`).join("\0"));
  return {
    schema: SCHEMA,
    source_revision: sourceRevision,
    generated_by: "scripts/company-os-capability-graph.mjs",
    authority_note: "diagnostic projection only; Company OS policy, receipts, and PostgreSQL remain authoritative",
    seams,
    diagnostics: {
      duplicate_provider_interfaces: duplicateProviderInterfaces,
      orphan_providers: providerWithoutConsumers,
      undocumented_interfaces: undocumentedInterfaceRows(root, contents),
    },
  };
}

function main(argv) {
  const root = resolve(argv[0] || process.cwd());
  const graph = generateCapabilityGraph(root);
  const output = argv[1];
  if (output) writeFileSync(resolve(root, output), `${JSON.stringify(graph, null, 2)}\n`);
  else process.stdout.write(`${JSON.stringify(graph, null, 2)}\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(new URL(import.meta.url).pathname)) {
  main(process.argv.slice(2));
}
