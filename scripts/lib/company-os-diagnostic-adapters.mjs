import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { resolve, relative, sep } from "node:path";

export function sha256(value) {
  return `sha256:${createHash("sha256").update(value).digest("hex")}`;
}

function severity(value) {
  const level = String(value ?? "").toLowerCase();
  if (["blocker", "critical", "major", "error", "failure-note"].includes(level)) return "error";
  if (["minor", "warning", "warn"].includes(level)) return "warning";
  if (["info", "help"].includes(level)) return "info";
  return "note";
}

function position(value, fallback) {
  const line = Number(value?.line ?? value?.line_start ?? fallback?.line ?? 1);
  const column = Number(value?.column ?? value?.column_start ?? fallback?.column ?? 1);
  return {
    line: Number.isSafeInteger(line) && line > 0 ? line : 1,
    column: Number.isSafeInteger(column) && column > 0 ? column : 1,
  };
}

function boundedFrame(lines, startLine, endLine) {
  if (!Array.isArray(lines) || lines.length === 0) return null;
  const first = Math.max(1, startLine - 2);
  const last = Math.min(lines.length, Math.max(endLine, startLine) + 2, first + 20);
  return { start_line: first, lines: lines.slice(first - 1, last) };
}

function span(path, digest, start, end) {
  return { path, digest, start, end };
}

export async function loadSourceArtifacts(sourceRoot, paths) {
  const root = resolve(sourceRoot);
  const artifacts = new Map();
  for (const rawPath of [...new Set(paths)].sort()) {
    const absolute = resolve(root, rawPath);
    const inside = absolute === root || relative(root, absolute).split(sep)[0] !== "..";
    if (!inside) throw new Error(`diagnostic path escapes source root: ${rawPath}`);
    const bytes = await readFile(absolute);
    artifacts.set(rawPath.replaceAll("\\", "/"), {
      digest: sha256(bytes),
      lines: bytes.toString("utf8").split(/\r?\n/),
    });
  }
  return artifacts;
}

export function sourceSnapshotDigest(artifacts) {
  const framed = [...artifacts.entries()]
    .sort(([left], [right]) => left.localeCompare(right))
    .map(([path, artifact]) => `${path}\0${artifact.digest}\0`)
    .join("");
  return sha256(framed);
}

export function normalizeTyGitLab(report, artifacts) {
  if (!Array.isArray(report)) throw new Error("ty GitLab report must be an array");
  return report.map((entry) => {
    const path = String(entry?.location?.path ?? "").replaceAll("\\", "/");
    const artifact = artifacts.get(path);
    if (!path || !artifact) throw new Error(`source artifact is missing for ty diagnostic: ${path || "<empty>"}`);
    const begin = position(entry?.location?.positions?.begin);
    const end = position(entry?.location?.positions?.end, begin);
    const rule = String(entry?.check_name ?? "").trim();
    if (!rule) throw new Error(`ty diagnostic at ${path}:${begin.line} has no check_name`);
    const description = String(entry?.description ?? "").trim();
    const prefix = `${rule}:`;
    return {
      rule_id: rule,
      producer_fingerprint: String(entry?.fingerprint ?? sha256(`${path}\0${begin.line}\0${begin.column}\0${description}`)),
      severity: severity(entry?.severity),
      message: description.startsWith(prefix) ? description.slice(prefix.length).trim() : description,
      primary_span: span(path, artifact.digest, begin, end),
      related_spans: [],
      help: [],
      code_frame: boundedFrame(artifact.lines, begin.line, end.line),
      root_cause: { key: `ty:${rule}`, label: rule.replaceAll("-", " ") },
    };
  });
}

function cargoSpan(raw, artifacts) {
  const path = String(raw?.file_name ?? "").replaceAll("\\", "/");
  const artifact = artifacts.get(path);
  if (!path || !artifact) return null;
  const start = position({ line: raw.line_start, column: raw.column_start });
  const end = position({ line: raw.line_end, column: raw.column_end }, start);
  return span(path, artifact.digest, start, end);
}

export function normalizeCargoMessages(messages, artifacts) {
  const records = Array.isArray(messages)
    ? messages
    : String(messages).split(/\r?\n/).filter(Boolean).map((line) => JSON.parse(line));
  return records.flatMap((record) => {
    if (record?.reason !== "compiler-message" || !record.message) return [];
    const primaryRaw = record.message.spans?.find((candidate) => candidate.is_primary) ?? record.message.spans?.[0];
    const primary = cargoSpan(primaryRaw, artifacts);
    if (!primary) return [];
    const rule = String(record.message.code?.code ?? record.message.level ?? "compiler-message");
    const related = (record.message.spans ?? [])
      .filter((candidate) => candidate !== primaryRaw)
      .map((candidate) => cargoSpan(candidate, artifacts))
      .filter(Boolean);
    const help = (record.message.children ?? [])
      .filter((child) => ["help", "note"].includes(child.level) && child.message)
      .slice(0, 8)
      .map((child) => String(child.message));
    const artifact = artifacts.get(primary.path);
    return [{
      rule_id: rule,
      producer_fingerprint: sha256(`${rule}\0${record.message.message ?? ""}\0${primary.path}\0${primary.start.line}\0${primary.start.column}`),
      severity: severity(record.message.level),
      message: String(record.message.message ?? "compiler diagnostic"),
      primary_span: primary,
      related_spans: related.slice(0, 16),
      help,
      code_frame: boundedFrame(artifact?.lines, primary.start.line, primary.end.line),
      root_cause: { key: `cargo:${rule}`, label: rule },
    }];
  });
}

function diagnosticKey(value) {
  const normalized = String(value ?? "")
    .replace(/[^A-Za-z0-9._:/-]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return normalized || "unknown-metric";
}

export function normalizeBenchmarkComparison(report, artifacts, anchorPath) {
  if (!report || typeof report !== "object" || report.schema_version !== 1) {
    throw new Error("benchmark comparison must use schema_version 1");
  }
  if (!Array.isArray(report.metrics)) throw new Error("benchmark comparison metrics must be an array");
  if (!["pass", "fail"].includes(report.status)) throw new Error("benchmark comparison status must be pass or fail");
  const failedMetrics = report.metrics.filter((metric) => metric?.status === "fail");
  if ((report.status === "pass") !== (failedMetrics.length === 0)) {
    throw new Error("benchmark comparison status disagrees with its metric results");
  }
  const path = String(anchorPath ?? "").replaceAll("\\", "/");
  const artifact = artifacts.get(path);
  if (!path || !artifact) throw new Error(`benchmark diagnostic anchor is missing: ${path || "<empty>"}`);
  const isAbsoluteResult = report.schema === "hsm.company_benchmark_result.v1";
  return failedMetrics.map((metric) => {
    const name = String(metric?.name ?? "").trim();
    if (!name) throw new Error("benchmark comparison contains a failed metric without a name");
    const reasons = Array.isArray(metric.reasons)
      ? metric.reasons.map((reason) => String(reason).trim()).filter(Boolean).slice(0, 8)
      : [];
    const delta = metric.delta == null ? Number.NaN : Number(metric.delta);
    const deltaText = Number.isFinite(delta) ? `${(delta * 100).toFixed(2)}%` : "an unknown amount";
    const value = Number(metric.value);
    const measured = Number.isFinite(value)
      ? `${value.toLocaleString("en-US", { maximumSignificantDigits: 6 })}${metric.unit ? ` ${metric.unit}` : ""}`
      : "an unknown value";
    return {
      rule_id: isAbsoluteResult ? "benchmark-budget" : "performance-regression",
      producer_fingerprint: sha256(name),
      severity: "error",
      message: isAbsoluteResult
        ? `${name} measured ${measured}; benchmark admission failed${reasons.length ? `: ${reasons.join("; ")}` : ""}`
        : `${name} changed by ${deltaText}; benchmark admission failed${reasons.length ? `: ${reasons.join("; ")}` : ""}`,
      primary_span: span(path, artifact.digest, { line: 1, column: 1 }, { line: 1, column: 1 }),
      related_spans: [],
      help: reasons,
      code_frame: boundedFrame(artifact.lines, 1, 1),
      root_cause: {
        key: `benchmark:${diagnosticKey(name)}`.slice(0, 160),
        label: `Performance budget: ${name}`.slice(0, 240),
      },
    };
  });
}

export function buildCompleteSnapshot(options) {
  if (!options.rawOutputRef) throw new Error("rawOutputRef is required for a complete diagnostic snapshot");
  if (!/^sha256:[0-9a-f]{64}$/.test(options.sourceDigest ?? "")) {
    throw new Error("sourceDigest is required and must bind the complete analyzed source manifest");
  }
  return {
    snapshot_status: "complete",
    idempotency_key: options.idempotencyKey,
    producer: { name: options.producer, version: options.producerVersion ?? null },
    package: options.package ?? "",
    workspace_ref: options.workspaceRef,
    source_revision: options.sourceRevision,
    source_digest: options.sourceDigest,
    task_id: options.taskId ?? null,
    agent_run_id: options.agentRunId ?? null,
    receipt_ref: options.receiptRef ?? null,
    raw_output_ref: options.rawOutputRef,
    observed_at: options.observedAt ?? new Date().toISOString(),
    findings: options.findings,
  };
}
