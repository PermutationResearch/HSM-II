// Content fingerprints for a single Bead as `br show <id> --json` returns it.
//
// br keeps no addressable past states, so these digests stand in for version
// tokens: they detect that a Bead changed, they cannot recover what it said.
//
// Two field sets serve two jobs:
//   revision  — every operator-visible field, for guarded writes. Any concurrent
//               edit (reassignment, new comment, dependency change) is a conflict.
//   citation  — only what a lesson or gate verdict can depend on (wording,
//               acceptance criteria, outcome). Comments and assignment churn
//               must not invalidate every citation of the Bead.
// Timestamps, provenance paths, and dependency targets' own status are excluded
// from both: they change without anyone editing this Bead.

import { createHash } from "node:crypto";

const REVISION_SCALARS = [
  "id", "title", "description", "design", "acceptance_criteria", "notes",
  "status", "priority", "issue_type", "assignee", "owner", "close_reason",
  "external_ref", "estimated_minutes", "defer_until", "deleted_at",
];

const CITATION_SCALARS = [
  "id", "title", "description", "design", "acceptance_criteria",
  "issue_type", "status", "close_reason",
];

export const CITATION_DIGITS = 12;
// `bead:<id>@<12 hex>`; the `bead:` prefix keeps e-mail addresses and other
// `x@hex` text from reading as citations.
export const CITATION_PATTERN = /\bbead:([A-Za-z0-9][A-Za-z0-9._-]{0,127})@([0-9a-f]{12})\b/g;

export function issueFromShow(payload) {
  if (Array.isArray(payload)) return payload[0] ?? null;
  if (payload && typeof payload === "object" && payload.issue && typeof payload.issue === "object") {
    return payload.issue;
  }
  return payload && typeof payload === "object" ? payload : null;
}

function scalar(issue, field) {
  const value = issue[field];
  return value === undefined || value === "" ? null : value;
}

function sha256(value) {
  return createHash("sha256").update(JSON.stringify(value)).digest("hex");
}

export function revisionFields(issue) {
  const fields = { schema: "hsm.bead_revision.v1" };
  for (const field of REVISION_SCALARS) fields[field] = scalar(issue, field);
  fields.labels = [...(issue.labels ?? [])].map(String).sort();
  // `br show` lists dependencies as {id, dependency_type, status, ...}; the
  // JSONL stores {depends_on_id, type}. Accept both, keep only the edge.
  fields.dependencies = (issue.dependencies ?? [])
    .map((dependency) => `${dependency.id ?? dependency.depends_on_id}:${dependency.dependency_type ?? dependency.type ?? "blocks"}`)
    .sort();
  const commentIds = (issue.comments ?? []).map((comment) => Number(comment.id)).filter(Number.isFinite);
  fields.comment_count = commentIds.length;
  fields.last_comment_id = commentIds.length ? Math.max(...commentIds) : null;
  return fields;
}

export function revisionFingerprint(issue) {
  return sha256(revisionFields(issue));
}

export function citationFingerprint(issue) {
  const fields = { schema: "hsm.bead_citation.v1" };
  for (const field of CITATION_SCALARS) fields[field] = scalar(issue, field);
  return sha256(fields);
}

export function citationToken(issue) {
  return `bead:${issue.id}@${citationFingerprint(issue).slice(0, CITATION_DIGITS)}`;
}

export function parseCitations(text) {
  return [...text.matchAll(CITATION_PATTERN)].map((match) => ({
    token: match[0],
    bead_id: match[1],
    fingerprint: match[2],
    index: match.index,
  }));
}
