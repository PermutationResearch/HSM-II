import { createHash } from "node:crypto";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
function canonical(value) {
  if (Array.isArray(value)) return value.map(canonical);
  if (value && typeof value === "object") return Object.fromEntries(Object.keys(value).sort().map((key) => [key, canonical(value[key])]));
  return value;
}
export function publicationDigest(payload) {
  return createHash("sha256").update(JSON.stringify(canonical(payload))).digest("hex");
}
export function validatePublication(payload) {
  const allowed = new Set(["schema", "companyId", "episodeId", "externalRef", "title", "type", "priority", "labels", "description", "acceptanceCriteria", "sourceEventIds", "context", "dependencyExternalRefs", "executionPolicy"]);
  if (!payload || typeof payload !== "object" || Array.isArray(payload) || Object.keys(payload).some((key) => !allowed.has(key))) throw new Error("unsupported world repair publication payload");
  if (payload.schema !== "hsm.company_os.world_repair_publication.v1" || !UUID.test(payload.companyId) || !UUID.test(payload.episodeId)) throw new Error("invalid publication schema or tenant identifiers");
  if (payload.externalRef !== `companyos-world-repair:${payload.companyId}:${payload.episodeId}`) throw new Error("externalRef must match companyId and episodeId exactly");
  for (const key of ["title", "acceptanceCriteria"]) if (typeof payload[key] !== "string" || !payload[key].trim() || payload[key].length > 8000) throw new Error(`invalid publication ${key}`);
  if (payload.description !== undefined && (typeof payload.description !== "string" || payload.description.length > 8000)) throw new Error("invalid publication description");
  if (payload.type !== "bug" || !Number.isInteger(payload.priority) || payload.priority < 0 || payload.priority > 4) throw new Error("invalid publication type or priority");
  if (!Array.isArray(payload.labels) || !payload.labels.includes("world-repair") || new Set(payload.labels).size !== payload.labels.length || payload.labels.some((label) => typeof label !== "string" || !/^[a-zA-Z0-9:_-]{1,128}$/.test(label) || (label === "company-os-auto" && !(payload.executionPolicy?.unattended === true && UUID.test(payload.executionPolicy?.decisionReceiptId || ""))))) throw new Error("invalid labels: unattended execution requires separate human policy");
  if (!Array.isArray(payload.sourceEventIds) || !payload.sourceEventIds.length || payload.sourceEventIds.some((id) => !UUID.test(id))) throw new Error("invalid sourceEventIds");
  if (!payload.context || Object.keys(payload.context).some((key) => key !== "artifactId") || !UUID.test(payload.context.artifactId)) throw new Error("invalid private context artifact reference");
  if (payload.executionPolicy !== undefined && (!payload.executionPolicy || Array.isArray(payload.executionPolicy) || Object.keys(payload.executionPolicy).some((key) => !["unattended", "decisionReceiptId", "builderAgentId"].includes(key)) || typeof payload.executionPolicy.unattended !== "boolean" || (payload.executionPolicy.builderAgentId != null && !UUID.test(payload.executionPolicy.builderAgentId)) || (payload.executionPolicy.unattended && (!UUID.test(payload.executionPolicy.decisionReceiptId || "") || !UUID.test(payload.executionPolicy.builderAgentId || ""))))) throw new Error("invalid reviewed executionPolicy");
  if (payload.dependencyExternalRefs !== undefined && (!Array.isArray(payload.dependencyExternalRefs) || payload.dependencyExternalRefs.length > 32 || new Set(payload.dependencyExternalRefs).size !== payload.dependencyExternalRefs.length || payload.dependencyExternalRefs.some((ref) => typeof ref !== "string" || !ref.startsWith(`companyos-world-repair:${payload.companyId}:`) || !UUID.test(ref.split(":")[2]) || ref === payload.externalRef))) throw new Error("invalid tenant-bound dependencyExternalRefs");
  return payload;
}
function parse(result, label) {
  if (result.status !== 0) throw new Error(`${label} failed: ${result.stderr || result.stdout || result.error || result.status}`);
  try { return JSON.parse(result.stdout); } catch { throw new Error(`${label} returned invalid JSON`); }
}
// Caller owns the existing governed mutation lock for this entire operation.
export function ensureWorldRepair(payload, runBr, validateDependency) {
  validatePublication(payload);
  const digest = publicationDigest(payload);
  const marker = `World-repair-publication: sha256:${digest}`;
  const description = `${payload.description || "World failure context is available through Company OS artifact authorization."}\n\n${marker}`;
  function lookup() {
    const listing = parse(runBr(["list", "--all", "--limit", "0", "--json", "--no-auto-import", "--no-auto-flush"]), "external reference lookup");
    const listed = Array.isArray(listing) ? listing : listing.issues;
    if (listing.has_more) throw new Error("external reference lookup incomplete");
    if (!Array.isArray(listed)) throw new Error("external reference lookup returned invalid issue list");
    const matches = listed.filter((issue) => issue.external_ref === payload.externalRef);
    if (matches.length > 1) throw new Error("duplicate external reference; reconciliation required");
    if (!matches.length) return null;
    const shown = parse(runBr(["show", matches[0].id, "--json", "--no-auto-import", "--no-auto-flush"]), "publication readback");
    const issue = Array.isArray(shown) ? shown[0] : shown.issue || shown;
    if (issue.external_ref !== payload.externalRef || issue.description !== description || issue.title !== payload.title || issue.acceptance_criteria !== payload.acceptanceCriteria || issue.issue_type !== payload.type || issue.priority !== payload.priority || JSON.stringify([...(issue.labels || [])].sort()) !== JSON.stringify([...payload.labels].sort())) throw new Error("immutable publication mismatch; reconciliation required");
    return issue;
  }
  // Resolve every prerequisite before creating any runnable bead.
  const dependencyRefs = payload.dependencyExternalRefs || [];
  const snapshot = parse(runBr(["list", "--all", "--limit", "0", "--json", "--no-auto-import", "--no-auto-flush"]), "repair dependency lookup");
  const rows = Array.isArray(snapshot) ? snapshot : snapshot.issues;
  if (!Array.isArray(rows) || snapshot.has_more) throw new Error("incomplete repair dependency lookup");
  const parents = dependencyRefs.map((ref) => {
    const matches = rows.filter((row) => row.external_ref === ref);
    if (matches.length !== 1) throw new Error("unresolved or duplicate repair dependency; publication deferred");
    const shown = parse(runBr(["show", matches[0].id, "--json", "--no-auto-import", "--no-auto-flush"]), "repair dependency readback");
    const parent = Array.isArray(shown) ? shown[0] : shown.issue || shown;
    if (!parent.labels?.includes("world-repair") || !/World-repair-publication: sha256:[a-f0-9]{64}/.test(parent.description || "")) throw new Error("repair dependency is not a canonical governed publication");
    return parent;
  });
  let issue = lookup();
  let created = false;
  if (!issue) {
    const result = runBr(["create", "--title", payload.title, "--type", payload.type, "--priority", String(payload.priority), "--description", description, "--acceptance-criteria", payload.acceptanceCriteria, "--labels", payload.labels.join(","), "--external-ref", payload.externalRef, ...(parents.length ? ["--status", "deferred"] : []), "--json"]);
    // A failed/lost create response can still have committed. Read back first.
    issue = lookup();
    if (!issue) throw new Error(`publication creation not observed: ${result.stderr || result.stdout || result.status}`);
    created = true;
  }
  for (const parent of parents) {
    const existing = (issue.dependencies || []).find((edge) => (edge.id || edge.depends_on_id) === parent.id && ["blocks", "related"].includes(edge.dependency_type || edge.type));
    if (existing) continue;
    if (issue.status !== "deferred") throw new Error("repair dependency edges missing on runnable bead; reconciliation required");
    const type = ["closed", "tombstone"].includes(parent.status) ? "related" : "blocks";
    const args = ["dep", "add", issue.id, parent.id, "--type", type, "--json"];
    if (!validateDependency) throw new Error("governed dependency validation required");
    validateDependency(args);
    parse(runBr(args), "governed repair dependency add");
    issue = lookup();
    if (!(issue.dependencies || []).some((edge) => (edge.id || edge.depends_on_id) === parent.id && (edge.dependency_type || edge.type) === type)) throw new Error("repair dependency readback ambiguous");
  }
  if (parents.length && issue.status === "deferred") { parse(runBr(["undefer", issue.id, "--json"]), "repair dependency activation"); issue = lookup(); }
  return { schema: "hsm.br_governed.world_repair_ensure.v1", beadId: issue.id, externalRef: payload.externalRef, payloadDigest: digest, created, status: issue.status, dependencyBeadIds: parents.map((parent) => parent.id) };
}
