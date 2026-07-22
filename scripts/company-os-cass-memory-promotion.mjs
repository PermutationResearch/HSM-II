#!/usr/bin/env node
// Maps the real cass_memory_system (cm) command contract into Company OS
// persona memory-promotion evidence. Only deterministic, non-LLM cm read
// commands are used (context/top/stats/stale/similar) so evidence generation
// never depends on provider credentials. Missing or failed commands are
// reported as unavailable_reason instead of being upgraded into claims.
import { spawnSync } from "node:child_process";
import { cwd as processCwd } from "node:process";

export const CASS_MEMORY_PROMOTION_SCHEMA = "company_os.cass_memory_promotion_evidence.v1";

// cm read commands whose success is required before the evidence is trusted.
const REQUIRED_COMMANDS = ["cm context", "cm top", "cm stats", "cm stale"];

function clampConfidence(value) {
  const num = Number(value);
  if (!Number.isFinite(num)) return null;
  if (num < 0) return 0;
  if (num > 1) return 1;
  return num;
}

function cleanText(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function findCommand(commands, prefix) {
  return commands.find((entry) => typeof entry?.command === "string" && entry.command.startsWith(prefix)) ?? null;
}

function dataOf(command) {
  return command?.json?.data ?? null;
}

function mapBullet(bullet) {
  if (!bullet || typeof bullet !== "object") return null;
  const rule = cleanText(bullet.text ?? bullet.rule ?? bullet.content);
  if (!rule) return null;
  return {
    id: cleanText(bullet.id) ?? null,
    rule,
    confidence: clampConfidence(bullet.score ?? bullet.effectiveness ?? bullet.confidence),
    scope: cleanText(bullet.scope) ?? null,
    category: cleanText(bullet.category ?? bullet.kind) ?? null,
    evidenceRefs: Array.isArray(bullet.evidenceRefs) ? bullet.evidenceRefs.filter((ref) => typeof ref === "string") : [],
  };
}

function mapAntiPattern(entry, source) {
  if (!entry || typeof entry !== "object") return null;
  const rule = cleanText(entry.text ?? entry.rule ?? entry.content ?? entry.message);
  if (!rule) return null;
  return { id: cleanText(entry.id) ?? null, rule, source };
}

/**
 * Pure mapper: turn captured cm command results into the evidence contract.
 * @param {{ cmInstalled: boolean, commands: Array<{command:string, ok:boolean, status?:number, json:any}>, candidateRule?: string|null, cwd?: string }} input
 */
export function mapCassMemoryPromotionEvidence({ cmInstalled, commands = [], candidateRule = null, cwd = null }) {
  const commandContract = commands.map((entry) => ({
    command: entry.command,
    ok: entry.ok === true,
    status: entry.status ?? null,
  }));

  if (!cmInstalled) {
    return {
      schema: CASS_MEMORY_PROMOTION_SCHEMA,
      source: "cass_memory_system",
      cwd,
      cm_installed: false,
      available: false,
      command_contract: commandContract,
      playbook_total: null,
      promoted_rules: [],
      relevant_rules: [],
      anti_patterns: [],
      candidate_backing: null,
      confidenceDecay: null,
      unavailable_reason:
        "cm executable not found on PATH; external cass_memory_system is not reachable for memory-promotion evidence.",
    };
  }

  const failedRequired = REQUIRED_COMMANDS.filter((prefix) => {
    const entry = findCommand(commands, prefix);
    return !entry || entry.ok !== true;
  });

  const context = dataOf(findCommand(commands, "cm context"));
  const top = dataOf(findCommand(commands, "cm top"));
  const stats = dataOf(findCommand(commands, "cm stats"));
  const stale = dataOf(findCommand(commands, "cm stale"));
  const similar = dataOf(findCommand(commands, "cm similar"));

  const promotedRules = (Array.isArray(top?.bullets) ? top.bullets : []).map(mapBullet).filter(Boolean);
  const relevantRules = (Array.isArray(context?.relevantBullets) ? context.relevantBullets : [])
    .map(mapBullet)
    .filter(Boolean);
  const antiPatterns = [
    ...(Array.isArray(context?.antiPatterns) ? context.antiPatterns : []).map((entry) =>
      mapAntiPattern(entry, "anti_pattern"),
    ),
    ...(Array.isArray(context?.deprecatedWarnings) ? context.deprecatedWarnings : []).map((entry) =>
      mapAntiPattern(entry, "deprecated"),
    ),
  ].filter(Boolean);

  const playbookTotal = Number.isFinite(Number(stats?.total)) ? Number(stats.total) : null;

  const candidate = cleanText(candidateRule);
  const similarMatches = Array.isArray(similar?.results) ? similar.results.map(mapBullet).filter(Boolean) : [];
  const candidateBacking = candidate
    ? {
        rule: candidate,
        already_present: similarMatches.length > 0,
        matches: similarMatches,
      }
    : null;

  const confidenceDecay = {
    policy: "decay_without_recent_confirming_evidence",
    thresholdDays: Number.isFinite(Number(stale?.threshold)) ? Number(stale.threshold) : null,
    atRiskCount: Number.isFinite(Number(stats?.atRiskCount)) ? Number(stats.atRiskCount) : null,
    staleCount: Number.isFinite(Number(stats?.staleCount ?? stale?.count)) ? Number(stats?.staleCount ?? stale?.count) : null,
  };

  const available = failedRequired.length === 0;

  return {
    schema: CASS_MEMORY_PROMOTION_SCHEMA,
    source: "cass_memory_system",
    cwd,
    cm_installed: true,
    available,
    command_contract: commandContract,
    playbook_total: playbookTotal,
    promoted_rules: promotedRules,
    relevant_rules: relevantRules,
    anti_patterns: antiPatterns,
    candidate_backing: candidateBacking,
    confidenceDecay,
    unavailable_reason: available
      ? null
      : `cm is installed but required read commands failed: ${failedRequired.join(", ")}. Memory-promotion evidence is not trustworthy until they succeed.`,
  };
}

function runCm(args, cwd) {
  const result = spawnSync("cm", args, { cwd, encoding: "utf8", maxBuffer: 1024 * 1024 * 5 });
  let json = null;
  try {
    json = JSON.parse(result.stdout || "null");
  } catch {
    json = null;
  }
  return {
    command: `cm ${args.join(" ")}`,
    ok: result.status === 0,
    status: result.status,
    json,
  };
}

function cmInstalled(cwd) {
  const probe = spawnSync("which", ["cm"], { cwd, encoding: "utf8" });
  return probe.status === 0;
}

/**
 * Impure collector: probe cm and run the deterministic read commands.
 * @param {{ query?: string, candidateRule?: string|null, cwd?: string }} [input]
 */
export function collectCassMemoryPromotionEvidence({ query = "Company OS persona memory promotion readiness", candidateRule = null, cwd = process.env.HSM_REPO_ROOT || processCwd() } = {}) {
  if (!cmInstalled(cwd)) {
    return mapCassMemoryPromotionEvidence({ cmInstalled: false, commands: [], candidateRule, cwd });
  }
  const commands = [
    runCm(["context", query, "--json"], cwd),
    runCm(["top", "--json"], cwd),
    runCm(["stats", "--json"], cwd),
    runCm(["stale", "--json"], cwd),
  ];
  if (cleanText(candidateRule)) {
    commands.push(runCm(["similar", candidateRule, "--json"], cwd));
  }
  return mapCassMemoryPromotionEvidence({ cmInstalled: true, commands, candidateRule, cwd });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log(JSON.stringify(collectCassMemoryPromotionEvidence({ candidateRule: process.argv[2] ?? null }), null, 2));
}
