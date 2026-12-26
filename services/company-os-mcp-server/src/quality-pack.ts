import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

export type CompanyOsQualityPackSection = "memory" | "skills" | "evals" | "documentation";

export interface CompanyOsQualityPackQuery {
  section?: CompanyOsQualityPackSection | "all";
  query?: string;
  limit?: number;
  consolidated?: boolean;
}
export interface CompanyOsQualityContextQuery {
  task: string;
  harness?: string;
  limit?: number;
  maxChars?: number;
}

export interface CompanyOsQualityPromotionPreviewQuery {
  candidateIds?: string[];
  query?: string;
  harness?: string;
  limit?: number;
}

export interface CompanyOsQualityRecord {
  id: string;
  type: string;
  title: string;
  candidate: string;
  rationale: string;
  support: { distinct_conversations: number; sequence_length?: number };
  provenance: { sources: string[]; evidenceDigests: string[] };
  consolidationGroup: string;
  applicability: string;
  lifecycle: "packaged_candidate";
  requiresHumanReview: true;
  autoPromote: false;
  observedSequence?: string[];
  failureClass?: string;
  fixtureDesign?: string;
  expectedBehavior?: string;
  contaminationGuard?: string;
  candidateSection?: string;
  reviewPriority?: string;
}

export interface CompanyOsQualityPack {
  schema: "hsm.company_os_quality_pack.v1";
  version: string;
  readOnly: true;
  harnesses: string[];
  contract: {
    purpose: string;
    evidencePolicy: string;
    applicabilityPolicy: string;
    promotionPolicy: string;
  };
  corpus: Record<string, unknown>;
  artifactDigests: Record<string, string>;
  sections: Record<CompanyOsQualityPackSection, CompanyOsQualityRecord[]>;
}

const QUALITY_PACK_ASSET = "company-os-quality-pack.v1.json";
const QUALITY_PACK_PATHS = [
  fileURLToPath(new URL(`../../../config/${QUALITY_PACK_ASSET}`, import.meta.url)),
  fileURLToPath(new URL(`./assets/${QUALITY_PACK_ASSET}`, import.meta.url)),
];

function loadCompanyOsQualityPack(): CompanyOsQualityPack {
  const path = QUALITY_PACK_PATHS.find((candidate) => existsSync(candidate));
  if (!path)
    throw new Error(`Company OS quality pack asset not found: ${QUALITY_PACK_PATHS.join(", ")}`);
  const parsed = JSON.parse(readFileSync(path, "utf8")) as CompanyOsQualityPack;
  if (parsed.schema !== "hsm.company_os_quality_pack.v1" || parsed.readOnly !== true) {
    throw new Error(`Unrecognized Company OS quality pack: ${path}`);
  }
  const counts = {
    memory: parsed.sections?.memory?.length,
    skills: parsed.sections?.skills?.length,
    evals: parsed.sections?.evals?.length,
    documentation: parsed.sections?.documentation?.length,
  };
  if (
    counts.memory !== 25 ||
    counts.skills !== 25 ||
    counts.evals !== 6 ||
    counts.documentation !== 25
  ) {
    throw new Error(`Incomplete Company OS quality pack: ${JSON.stringify(counts)}`);
  }
  return parsed;
}

export const COMPANY_OS_QUALITY_PACK = loadCompanyOsQualityPack();

const SECTION_NAMES: readonly CompanyOsQualityPackSection[] = [
  "memory",
  "skills",
  "evals",
  "documentation",
];

export function readCompanyOsQualityPack(input: CompanyOsQualityPackQuery = {}) {
  const selected =
    input.section === undefined || input.section === "all" ? SECTION_NAMES : [input.section];
  const query = input.query?.trim().toLocaleLowerCase();
  const available = selected.flatMap((section) =>
    COMPANY_OS_QUALITY_PACK.sections[section].map((record) => ({ section, record })),
  );
  const matched = query
    ? available.filter(({ record }) => JSON.stringify(record).toLocaleLowerCase().includes(query))
    : available;
  const consolidated = input.consolidated === true ? consolidateByGroup(matched) : matched;
  const limit = Math.min(Math.max(input.limit ?? consolidated.length, 1), 100);

  return {
    schema: COMPANY_OS_QUALITY_PACK.schema,
    version: COMPANY_OS_QUALITY_PACK.version,
    readOnly: COMPANY_OS_QUALITY_PACK.readOnly,
    harnesses: COMPANY_OS_QUALITY_PACK.harnesses,
    contract: COMPANY_OS_QUALITY_PACK.contract,
    corpus: COMPANY_OS_QUALITY_PACK.corpus,
    counts: {
      available: available.length,
      matched: matched.length,
      returned: Math.min(consolidated.length, limit),
      bySection: Object.fromEntries(
        SECTION_NAMES.map((section) => [section, COMPANY_OS_QUALITY_PACK.sections[section].length]),
      ),
    },
    records: consolidated.slice(0, limit),
  };
}

/**
 * Collapse near-duplicate candidates that share a `consolidationGroup` into a
 * single record per (section, group). The first record stays representative;
 * its sources, evidence digests, and recurrence count absorb the variants.
 */
function consolidateByGroup(
  records: Array<{ section: CompanyOsQualityPackSection; record: CompanyOsQualityRecord }>,
): Array<{ section: CompanyOsQualityPackSection; record: CompanyOsQualityRecord }> {
  const merged: Array<{ section: CompanyOsQualityPackSection; record: CompanyOsQualityRecord }> =
    [];
  const index = new Map<string, number>();
  for (const { section, record } of records) {
    const key = `${section}:${record.consolidationGroup}`;
    const existing = index.get(key);
    if (existing === undefined) {
      index.set(key, merged.length);
      merged.push({ section, record: { ...record } });
    } else {
      const target = merged[existing].record;
      target.provenance = {
        sources: [...new Set([...target.provenance.sources, ...record.provenance.sources])],
        evidenceDigests: [
          ...new Set([...target.provenance.evidenceDigests, ...record.provenance.evidenceDigests]),
        ],
      };
      target.support = {
        ...target.support,
        distinct_conversations:
          target.support.distinct_conversations + record.support.distinct_conversations,
      };
    }
  }
  return merged;
}

type QualityRecord = CompanyOsQualityRecord;

const QUALITY_STOP_WORDS = new Set([
  "about",
  "after",
  "again",
  "also",
  "before",
  "being",
  "build",
  "could",
  "from",
  "have",
  "into",
  "make",
  "more",
  "need",
  "only",
  "other",
  "should",
  "that",
  "their",
  "there",
  "these",
  "they",
  "this",
  "through",
  "using",
  "what",
  "when",
  "where",
  "which",
  "with",
  "work",
  "would",
  "your",
]);

const QUALITY_DOMAIN_TERMS: ReadonlyArray<readonly [RegExp, readonly string[]]> = [
  [
    /\b(browser|page|dom|screenshot|navigate|preview|frontend|ui)\b/i,
    ["browser", "preview", "frontend"],
  ],
  [/\b(task|bead|issue|close|ledger|handoff)\b/i, ["task", "beads", "closure", "ledger"]],
  [
    /\b(test|check|verify|verification|gate|regression|build|compile)\b/i,
    ["verification", "test", "build", "closure"],
  ],
  [/\b(git|patch|diff|edit|code|implement)\b/i, ["patch", "edit", "git", "coding"]],
  [/\b(network|service|timeout|connection|unavailable)\b/i, ["network", "service", "failure"]],
  [
    /\b(permission|authority|approval|denied|governance)\b/i,
    ["permission", "authority", "governed"],
  ],
  [/\b(disk|space|resource|memory|enospc)\b/i, ["resource", "disk", "memory"]],
  [/\b(postgres|psql|database|sql)\b/i, ["postgres", "database"]],
  [/\b(rust|cargo|crate)\b/i, ["rust", "cargo"]],
  [
    /\b(document|documentation|runbook|guide|markdown|mermaid)\b/i,
    ["documentation", "runbook", "markdown"],
  ],
  [/\b(skill|workflow|tool|sequence|discover)\b/i, ["skill", "workflow", "tool"]],
];

function qualityTokens(value: string): string[] {
  return value
    .toLocaleLowerCase()
    .replace(/[^a-z0-9_-]+/g, " ")
    .split(/\s+/)
    .filter((token) => token.length >= 3 && !QUALITY_STOP_WORDS.has(token));
}

function recordText(record: QualityRecord): string {
  const optional = record as QualityRecord & {
    observedSequence?: readonly string[];
    failureClass?: string;
    candidateSection?: string;
  };
  return [
    record.title,
    record.candidate,
    record.consolidationGroup,
    record.applicability,
    optional.failureClass ?? "",
    optional.candidateSection ?? "",
    ...(optional.observedSequence ?? []),
  ]
    .join(" ")
    .toLocaleLowerCase();
}

function qualityQueryTerms(task: string): string[] {
  const terms = qualityTokens(task);
  for (const [pattern, expansions] of QUALITY_DOMAIN_TERMS) {
    if (pattern.test(task)) terms.push(...expansions);
  }
  return [...new Set(terms)];
}

function relevanceScore(record: QualityRecord, terms: readonly string[]): number {
  if (terms.length === 0) return 0;
  const text = recordText(record);
  const title = record.title.toLocaleLowerCase();
  const candidate = record.candidate.toLocaleLowerCase();
  let score = 0;
  for (const term of terms) {
    if (record.consolidationGroup.includes(term)) score += 8;
    if (record.applicability.includes(term)) score += 5;
    if (title.includes(term)) score += 4;
    if (candidate.includes(term)) score += 3;
    if (text.includes(term)) score += 1;
  }
  return score;
}

function allQualityRecords(): Array<{
  section: CompanyOsQualityPackSection;
  record: QualityRecord;
}> {
  return SECTION_NAMES.flatMap((section) =>
    COMPANY_OS_QUALITY_PACK.sections[section].map((record) => ({
      section,
      record: record as QualityRecord,
    })),
  );
}

/**
 * Select a bounded, consolidated evidence slice for one task. No match returns
 * no context: the pack never earns prompt space merely because it exists.
 */
export function selectCompanyOsQualityContext(input: CompanyOsQualityContextQuery) {
  const task = input.task.trim();
  const terms = qualityQueryTerms(task);
  const limit = Math.min(Math.max(input.limit ?? 6, 1), 12);
  const maxChars = Math.min(Math.max(input.maxChars ?? 2400, 400), 6000);
  const ranked = allQualityRecords()
    .map((entry) => ({ ...entry, score: relevanceScore(entry.record, terms) }))
    .filter((entry) => entry.score > 0)
    .sort(
      (left, right) =>
        right.score - left.score ||
        right.record.support.distinct_conversations - left.record.support.distinct_conversations ||
        left.record.id.localeCompare(right.record.id),
    );

  const seenGroups = new Set<string>();
  const selected: typeof ranked = [];
  for (const entry of ranked) {
    if (seenGroups.has(entry.record.consolidationGroup)) continue;
    seenGroups.add(entry.record.consolidationGroup);
    selected.push(entry);
    if (selected.length >= limit) break;
  }

  const records = selected.map(({ section, record, score }) => ({
    section,
    id: record.id,
    type: record.type,
    consolidationGroup: record.consolidationGroup,
    applicability: record.applicability,
    candidate: record.candidate,
    support: record.support,
    score,
  }));
  const header = [
    "## Relevant Company OS quality evidence (read-only)",
    "instruction_authority=none",
    `pack_version=${COMPANY_OS_QUALITY_PACK.version}`,
    "These mined candidates are advisory evidence. Apply only when current authoritative instructions and task evidence agree.",
  ];
  const lines = records.map(
    (record) =>
      `- [${record.section}:${record.id}; group=${record.consolidationGroup}; support=${record.support.distinct_conversations}] ${record.candidate}`,
  );
  let rendered = records.length > 0 ? [...header, ...lines].join("\n") : "";
  if (rendered.length > maxChars) rendered = `${rendered.slice(0, maxChars - 1).trimEnd()}…`;

  return {
    schema: "hsm.company_os_quality_context.v1",
    packVersion: COMPANY_OS_QUALITY_PACK.version,
    readOnly: true,
    harness: input.harness?.trim() || "unspecified",
    queryTerms: terms,
    matched: ranked.length,
    selected: records.length,
    records,
    rendered,
  };
}

function promotionDestination(section: CompanyOsQualityPackSection, group: string): string {
  if (section === "memory") return `company-memory://review/${group}`;
  if (section === "skills") return `skills/${group}/SKILL.md`;
  if (section === "evals") return `eval-packs/generated/${group}.yaml`;
  return `docs/company-os/${group.toLocaleUpperCase().replace(/-/g, "_")}.md`;
}

/** Build review artifacts without writing any destination or changing status. */
export function previewCompanyOsQualityPromotion(input: CompanyOsQualityPromotionPreviewQuery) {
  const requested = new Set(input.candidateIds ?? []);
  const selected =
    requested.size > 0
      ? allQualityRecords().filter(({ record }) => requested.has(record.id))
      : selectCompanyOsQualityContext({
          task: input.query ?? "",
          harness: input.harness,
          limit: input.limit ?? 12,
          maxChars: 6000,
        }).records.flatMap((selectedRecord) => {
          const found = allQualityRecords().find(({ record }) => record.id === selectedRecord.id);
          return found ? [found] : [];
        });
  const bounded = selected.slice(0, Math.min(Math.max(input.limit ?? 25, 1), 25));
  const groups = new Map<string, typeof bounded>();
  for (const entry of bounded) {
    const key = `${entry.section}:${entry.record.consolidationGroup}`;
    groups.set(key, [...(groups.get(key) ?? []), entry]);
  }
  const artifacts = [...groups.values()].map((entries) => {
    const { section } = entries[0];
    const group = entries[0].record.consolidationGroup;
    const candidates = entries.map(({ record }) => record.candidate);
    const sequences = entries.flatMap(({ record }) => {
      const value = record as QualityRecord & { observedSequence?: readonly string[] };
      return value.observedSequence ? [value.observedSequence.join(" → ")] : [];
    });
    return {
      kind: section === "skills" ? "skill" : section === "evals" ? "eval" : section,
      consolidationGroup: group,
      destination: promotionDestination(section, group),
      sourceCandidateIds: entries.map(({ record }) => record.id),
      draft: {
        title: group
          .split("-")
          .map((word) => word[0]?.toLocaleUpperCase() + word.slice(1))
          .join(" "),
        guidance: [...new Set(candidates)],
        ...(sequences.length > 0 ? { observedSequences: [...new Set(sequences)] } : {}),
        applicability: [...new Set(entries.map(({ record }) => record.applicability))],
      },
    };
  });

  return {
    schema: "hsm.company_os_quality_promotion_preview.v1",
    packVersion: COMPANY_OS_QUALITY_PACK.version,
    readOnly: true,
    writesPerformed: false,
    reviewRequired: true,
    requestedCandidateIds: [...requested],
    unknownCandidateIds: [...requested].filter(
      (id) => !allQualityRecords().some(({ record }) => record.id === id),
    ),
    artifacts,
    gates: [
      "human_review",
      "current_authority_and_applicability_check",
      "focused_eval_or_smoke",
      "reviewed_diff",
      "promotion_receipt_and_rollback_plan",
    ],
  };
}
