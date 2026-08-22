#!/usr/bin/env node

// Dependency-free conformance checks for the language-neutral extension
// contract. JSON Schema validates shape; these checks cover the cross-field
// governance invariants that JSON Schema alone cannot express.

import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { resolve } from "node:path";

const MANIFEST_SCHEMA = "hsm.extension.manifest.v1";
const EVENT_SCHEMA = "hsm.extension.event.v1";
const ERROR_SCHEMA = "hsm.extension.error.v1";
const EFFECT_SCHEMA = "hsm.extension.effect.v1";
const NEGOTIATION_SCHEMA = "hsm.extension.negotiation.v1";
const LIFECYCLE_SCHEMA = "hsm.extension.lifecycle.v1";
const TOKEN_SCHEMA = "hsm.extension.capability_token.v1";
const INVOCATION_SCHEMA = "hsm.extension.invocation.v1";
const PROVIDER_RESOLUTION_SCHEMA = "hsm.extension.provider_resolution.v1";
const TELEMETRY_SCHEMA = "hsm.extension.telemetry.v1";
const POLICY_INPUT_SCHEMA = "hsm.extension.policy_input.v1";
const POLICY_ADVICE_SCHEMA = "hsm.extension.policy_advice.v1";
const POLICY_RESULT_SCHEMA = "hsm.extension.policy_result.v1";
const LIFECYCLE_METHODS = new Set([
  "initialize",
  "negotiate",
  "invoke",
  "event",
  "cancel",
  "suspend",
  "resume",
  "health",
  "finalize",
  "shutdown",
]);
const INVOCATION_LIFECYCLE_METHODS = new Set([
  "invoke",
  "event",
  "cancel",
  "suspend",
  "resume",
  "finalize",
]);
const EFFECTS = new Set([
  "pure",
  "read_only",
  "local_artifact",
  "database_mutation",
  "workspace_mutation",
  "external_mutation",
  "financial_effect",
  "communication_effect",
  "identity_or_permission_change",
  "destructive_effect",
]);
const REQUIRES_IDEMPOTENCY = new Set([
  "external_mutation",
  "financial_effect",
  "communication_effect",
  "identity_or_permission_change",
  "destructive_effect",
]);
const REQUIRES_VERIFICATION = new Set([
  "external_mutation",
  "financial_effect",
  "communication_effect",
  "identity_or_permission_change",
  "destructive_effect",
]);
const EFFECT_STATES = new Set([
  "prepared",
  "committed",
  "verified",
  "reconciliation_required",
  "failed",
]);
const EFFECT_TRANSITIONS = new Set([
  "prepared:committed",
  "prepared:reconciliation_required",
  "prepared:failed",
  "committed:verified",
  "committed:reconciliation_required",
  "committed:failed",
  "reconciliation_required:committed",
  "reconciliation_required:verified",
  "reconciliation_required:failed",
]);
const PROVIDER_ADMISSION_STATES = new Set(["staged", "reviewed", "trusted", "quarantined", "disabled", "revoked"]);
const PROVIDER_HEALTH_STATES = new Set(["healthy", "degraded", "unhealthy", "unknown"]);
const PROVIDER_FEATURES = new Set([
  "streaming",
  "cancellation",
  "resumability",
  "dry_run",
  "idempotency",
  "artifact_upload",
  "prepare_commit_verify",
]);
const PROVIDER_REJECTION_CODES = new Set([
  "admission_not_trusted",
  "tenant_disabled",
  "policy_denied",
  "capability_mismatch",
  "effect_mismatch",
  "resource_not_permitted",
  "health_observation_in_future",
  "health_stale",
  "health_unacceptable",
  "residency_denied",
  "required_feature_missing",
  "cost_ceiling_exceeded",
  "quality_floor_not_met",
]);
const TELEMETRY_EVENT_TYPES = new Set([
  "invocation_started",
  "capability_requested",
  "capability_admitted",
  "capability_denied",
  "external_call_started",
  "external_call_completed",
  "artifact_produced",
  "invocation_suspended",
  "invocation_resumed",
  "invocation_cancelled",
  "invocation_completed",
  "invocation_failed",
  "verification_completed",
]);
const TELEMETRY_ROUTING_MODES = new Set([
  "model",
  "tool",
  "retrieval",
  "fine_tune",
  "test_time_compute",
  "workflow",
  "hybrid",
]);
const TELEMETRY_TERMINAL_STATUSES = new Set([
  "non_terminal",
  "succeeded",
  "failed",
  "cancelled",
  "reconciliation_required",
]);
const TELEMETRY_VERIFIER_STATUSES = new Set([
  "not_run",
  "pending",
  "passed",
  "failed",
  "inconclusive",
]);
const TELEMETRY_ALLOWED_FIELDS = new Set([
  "schema", "eventId", "companyId", "taskId", "runId", "invocationId",
  "extensionId", "extensionVersion", "sequence", "attempt", "eventType",
  "capability", "effect", "routingMode", "occurredAt", "latencyMicros",
  "costMicrounits", "retryCount", "humanInterventionCount", "terminalStatus",
  "qualityMillis", "verifierStatus", "failureCode", "contextDigest",
  "trajectoryDigest", "correctionDigest", "verifierEvidenceDigest",
]);
const POLICY_INPUT_ALLOWED_FIELDS = new Set([
  "schema", "companyId", "taskId", "runId", "invocationId", "operationId", "extensionId",
  "extensionVersion", "capability", "effect", "resource", "idempotencyKeyDigest",
  "effectInputDigest", "preparedEffectDigest", "effectEnvelopeDigest", "coreDecision",
  "tenantPolicyStateVersion", "tenantPolicyDigest", "taskAuthorityDigest",
  "tenantDecision", "extensionRequirement", "taskDecision",
]);
const POLICY_ADVICE_ALLOWED_FIELDS = new Set([
  "schema", "policyExtensionId", "policyExtensionVersion", "inputDigest",
  "decision", "reasonCodes",
]);
const AUTHORITATIVE_POLICY_DECISIONS = new Set(["allow", "require_human_approval", "deny"]);
const EXTENSION_POLICY_ADVICE_DECISIONS = new Set(["abstain", "require_human_approval", "deny"]);
const HUMAN_POLICY_DECISIONS = new Set(["not_required", "pending", "approved", "denied"]);
const SECRET_SHAPED_FIELD = /(authorization|credential|secret|token|password|cookie|api[-_]?key|raw)/i;
const REMOTE_PROTOCOLS = new Set(["http", "https", "websocket", "ws", "wss", "mcp"]);
const IDENTIFIER = /^[A-Za-z0-9][A-Za-z0-9._:/-]*$/;
const SHA256 = /^sha256:[A-Fa-f0-9]{64}$/;
const RFC3339_DATE_TIME = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?(Z|[+-](\d{2}):(\d{2}))$/;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

const hasOwn = (value, key) => Object.prototype.hasOwnProperty.call(value, key);
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const nonEmpty = (value) => typeof value === "string" && value.trim().length > 0;
const pathIssue = (path, message) => `${path}: ${message}`;
const canonicalJson = (value) => {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (isObject(value)) {
    return `{${Object.keys(value).sort().map((key) => `${JSON.stringify(key)}:${canonicalJson(value[key])}`).join(",")}}`;
  }
  return JSON.stringify(value);
};
const canonicalDigest = (value) => `sha256:${createHash("sha256").update(canonicalJson(value)).digest("hex")}`;

export function extensionPolicyInputDigest(input) {
  return canonicalDigest(input);
}

function validateResourceScope(resource, path = "resource") {
  const errors = [];
  if (!isObject(resource)) return [pathIssue(path, "must be an object")];
  const expectedKeys = resource.scope === "invocation"
    ? ["scope"]
    : resource.scope === "tenant"
      ? ["resourceType", "scope"]
      : resource.scope === "exact"
        ? ["resourceId", "resourceType", "scope"]
        : [];
  if (expectedKeys.length === 0) {
    errors.push(pathIssue(`${path}.scope`, "must be invocation, tenant, or exact"));
    return errors;
  }
  if (canonicalJson(Object.keys(resource).sort()) !== canonicalJson(expectedKeys)) {
    errors.push(pathIssue(path, "contains fields inconsistent with its scope"));
  }
  if (resource.scope !== "invocation") checkIdentifier(errors, `${path}.resourceType`, resource.resourceType);
  if (resource.scope === "exact") {
    if (typeof resource.resourceId !== "string" || resource.resourceId.length === 0
        || [...resource.resourceId].length > 1024
        || resource.resourceId.startsWith(" ") || resource.resourceId.endsWith(" ")
        || /[\u0000-\u001f\u007f*?\[\]{}]/u.test(resource.resourceId)) {
      errors.push(pathIssue(`${path}.resourceId`, "must be an exact bounded ID without control or pattern characters"));
    }
  }
  return errors;
}

function resourcePermits(granted, requested) {
  if (granted.scope === "invocation") return requested.scope === "invocation";
  if (granted.scope === "tenant") {
    return (requested.scope === "tenant" || requested.scope === "exact")
      && granted.resourceType === requested.resourceType;
  }
  return granted.scope === "exact" && requested.scope === "exact"
    && granted.resourceType === requested.resourceType
    && granted.resourceId === requested.resourceId;
}

export function validateCapabilityToken(token) {
  const errors = [];
  if (!isObject(token)) return ["document: must be an object"];
  if (token.schema !== TOKEN_SCHEMA) errors.push(pathIssue("schema", `must be ${TOKEN_SCHEMA}`));
  if (!nonEmpty(token.tokenId)) errors.push(pathIssue("tokenId", "must not be empty"));
  for (const field of ["companyId", "principalId"]) {
    if (!UUID.test(token[field] ?? "")) errors.push(pathIssue(field, "must be a UUID"));
  }
  for (const field of ["taskId", "runId"]) {
    if (token[field] !== undefined && token[field] !== null && !UUID.test(token[field])) {
      errors.push(pathIssue(field, "must be a UUID when present"));
    }
  }
  checkIdentifier(errors, "extensionId", token.extensionId);
  if (!nonEmpty(token.extensionVersion)) errors.push(pathIssue("extensionVersion", "must not be empty"));
  if (!nonEmpty(token.audience)) errors.push(pathIssue("audience", "must not be empty"));
  if (!Number.isInteger(token.generationEpoch) || token.generationEpoch < 0) {
    errors.push(pathIssue("generationEpoch", "must be a non-negative integer"));
  }
  checkBoolean(errors, "delegable", token.delegable);
  const issued = Date.parse(token.issuedAt);
  const expires = Date.parse(token.expiresAt);
  if (Number.isNaN(issued)) errors.push(pathIssue("issuedAt", "must be an ISO date-time"));
  if (Number.isNaN(expires)) errors.push(pathIssue("expiresAt", "must be an ISO date-time"));
  if (!Number.isNaN(issued) && !Number.isNaN(expires)
      && (expires <= issued || expires - issued > 24 * 60 * 60 * 1000)) {
    errors.push(pathIssue("expiresAt", "must be after issuance and no more than 24 hours later"));
  }
  if (hasOwn(token, "capabilities") || hasOwn(token, "effectCeiling")) {
    errors.push(pathIssue("grants", "legacy ambient capability/effect fields are not accepted"));
  }
  if (!Array.isArray(token.grants) || token.grants.length === 0) {
    errors.push(pathIssue("grants", "must contain at least one explicit grant"));
    return errors;
  }
  const capabilities = new Set();
  for (const [index, grant] of token.grants.entries()) {
    const path = `grants[${index}]`;
    if (!isObject(grant)) {
      errors.push(pathIssue(path, "must be an object"));
      continue;
    }
    checkIdentifier(errors, `${path}.capability`, grant.capability);
    if (typeof grant.capability === "string") {
      const normalized = grant.capability.toLowerCase();
      if (capabilities.has(normalized)) errors.push(pathIssue(`${path}.capability`, "must be unique"));
      capabilities.add(normalized);
    }
    if (!EFFECTS.has(grant.effect)) errors.push(pathIssue(`${path}.effect`, "is not a supported effect class"));
    if (!Array.isArray(grant.resources) || grant.resources.length === 0) {
      errors.push(pathIssue(`${path}.resources`, "must contain at least one explicit scope"));
      continue;
    }
    const resources = new Set();
    for (const [resourceIndex, resource] of grant.resources.entries()) {
      errors.push(...validateResourceScope(resource, `${path}.resources[${resourceIndex}]`));
      const canonical = canonicalJson(resource);
      if (resources.has(canonical)) errors.push(pathIssue(`${path}.resources`, "contains a duplicate scope"));
      resources.add(canonical);
    }
  }
  return errors;
}

export function validateInvocation(invocation) {
  const errors = [];
  if (!isObject(invocation)) return ["document: must be an object"];
  if (invocation.schema !== INVOCATION_SCHEMA) errors.push(pathIssue("schema", `must be ${INVOCATION_SCHEMA}`));
  if (!UUID.test(invocation.invocationId ?? "")) errors.push(pathIssue("invocationId", "must be a UUID"));
  checkIdentifier(errors, "capability", invocation.capability);
  errors.push(...validateResourceScope(invocation.resource));
  errors.push(...validateCapabilityToken(invocation.token).map((error) => `token.${error}`));
  if (!nonEmpty(invocation.idempotencyKey)) errors.push(pathIssue("idempotencyKey", "must not be empty"));
  if (!hasOwn(invocation, "input")) errors.push(pathIssue("input", "is required"));
  if (!SHA256.test(invocation.inputDigest ?? "") || (hasOwn(invocation, "input")
      && invocation.inputDigest.toLowerCase() !== canonicalDigest(invocation.input))) {
    errors.push(pathIssue("inputDigest", "must match canonical invocation input"));
  }
  if (isObject(invocation.token) && Array.isArray(invocation.token.grants)
      && isObject(invocation.resource)) {
    const authorized = invocation.token.grants.some((grant) => grant.capability === invocation.capability
      && Array.isArray(grant.resources)
      && grant.resources.some((resource) => resourcePermits(resource, invocation.resource)));
    if (!authorized) errors.push(pathIssue("resource", "is not authorized by the capability grant"));
  }
  return errors;
}

function checkIdentifier(errors, path, value) {
  if (!nonEmpty(value) || !IDENTIFIER.test(value)) {
    errors.push(pathIssue(path, "must match the extension identifier pattern"));
  }
}

function checkBoundedIdentifier(errors, path, value) {
  checkIdentifier(errors, path, value);
  if (typeof value === "string" && value.length > 256) {
    errors.push(pathIssue(path, "must not exceed 256 ASCII bytes"));
  }
}

function checkSafeInteger(errors, path, value, maximum = Number.MAX_SAFE_INTEGER) {
  if (!Number.isSafeInteger(value) || value < 0 || value > maximum) {
    errors.push(pathIssue(path, `must be an integer in 0..=${maximum}`));
  }
}

function isRfc3339DateTime(value) {
  if (typeof value !== "string") return false;
  const match = RFC3339_DATE_TIME.exec(value);
  if (match === null || Number.isNaN(Date.parse(value))) return false;
  const [, year, month, day, hour, minute, second, , zone, offsetHour, offsetMinute] = match;
  const [y, mon, d, h, min, sec] = [year, month, day, hour, minute, second].map(Number);
  if (mon < 1 || mon > 12 || h > 23 || min > 59 || sec > 59) return false;
  const calendar = new Date(Date.UTC(y, mon - 1, d, h, min, sec));
  if (calendar.getUTCFullYear() !== y || calendar.getUTCMonth() !== mon - 1
      || calendar.getUTCDate() !== d || calendar.getUTCHours() !== h
      || calendar.getUTCMinutes() !== min || calendar.getUTCSeconds() !== sec) return false;
  return zone === "Z" || (Number(offsetHour) <= 23 && Number(offsetMinute) <= 59);
}

function checkUniqueIdentifiers(errors, path, value) {
  if (value === undefined) return;
  if (!Array.isArray(value)) {
    errors.push(pathIssue(path, "must be an array"));
    return;
  }
  const seen = new Set();
  for (const [index, item] of value.entries()) {
    checkIdentifier(errors, `${path}[${index}]`, item);
    if (typeof item === "string") {
      const normalized = item.toLowerCase();
      if (seen.has(normalized)) errors.push(pathIssue(path, `duplicate value '${item}'`));
      seen.add(normalized);
    }
  }
}

function checkBoolean(errors, path, value) {
  if (value !== undefined && typeof value !== "boolean") {
    errors.push(pathIssue(path, "must be a boolean"));
  }
}

function checkEntrypoint(errors, protocol, entrypoint) {
  if (!REMOTE_PROTOCOLS.has(protocol)) return;
  if (!nonEmpty(entrypoint) || /\s/.test(entrypoint) || !entrypoint.includes("://")) {
    errors.push(pathIssue("spec.entrypoint", "is required and must be a URI for remote protocols"));
    return;
  }
  try {
    new URL(entrypoint);
  } catch {
    errors.push(pathIssue("spec.entrypoint", "must be a valid URI"));
  }
}

export function validateManifest(manifest) {
  const errors = [];
  if (!isObject(manifest)) return ["document: must be an object"];
  if (manifest.apiVersion !== MANIFEST_SCHEMA) errors.push(pathIssue("apiVersion", `must be ${MANIFEST_SCHEMA}`));
  if (manifest.kind !== "Extension") errors.push(pathIssue("kind", "must be Extension"));

  const metadata = manifest.metadata;
  if (!isObject(metadata)) {
    errors.push(pathIssue("metadata", "must be an object"));
  } else {
    checkIdentifier(errors, "metadata.id", metadata.id);
    if (!nonEmpty(metadata.version)) errors.push(pathIssue("metadata.version", "must not be empty"));
    if (!nonEmpty(metadata.publisher)) errors.push(pathIssue("metadata.publisher", "must not be empty"));
    if (metadata.digest !== undefined && !SHA256.test(metadata.digest)) {
      errors.push(pathIssue("metadata.digest", "must be sha256:<64 hex characters>"));
    }
  }

  const spec = manifest.spec;
  if (!isObject(spec)) {
    errors.push(pathIssue("spec", "must be an object"));
    return errors;
  }
  checkIdentifier(errors, "spec.type", spec.type);
  checkIdentifier(errors, "spec.protocol", spec.protocol);
  checkEntrypoint(errors, spec.protocol, spec.entrypoint);
  if (!Array.isArray(spec.capabilities) || spec.capabilities.length === 0) {
    errors.push(pathIssue("spec.capabilities", "must contain at least one capability"));
  }

  const governance = isObject(spec.governance) ? spec.governance : {};
  checkBoolean(errors, "spec.governance.dryRun", governance.dryRun);
  checkBoolean(errors, "spec.governance.receipts", governance.receipts);
  for (const field of ["humanApproval", "idempotency", "verification"]) {
    if (governance[field] !== undefined && typeof governance[field] !== "string") {
      errors.push(pathIssue(`spec.governance.${field}`, "must be a string"));
    }
  }
  if (governance.humanApproval !== undefined && !new Set(["policy_controlled", "always", "never"]).has(governance.humanApproval)) {
    errors.push(pathIssue("spec.governance.humanApproval", "has an unsupported value"));
  }
  if (governance.idempotency !== undefined && !new Set(["optional", "required", "unsupported"]).has(governance.idempotency)) {
    errors.push(pathIssue("spec.governance.idempotency", "has an unsupported value"));
  }
  if (governance.verification !== undefined && !new Set(["optional", "required", "unsupported"]).has(governance.verification)) {
    errors.push(pathIssue("spec.governance.verification", "has an unsupported value"));
  }

  if (isObject(spec.lifecycle)) {
    const timeout = spec.lifecycle.timeoutSeconds ?? 30;
    if (!Number.isInteger(timeout) || timeout < 1 || timeout > 86400) {
      errors.push(pathIssue("spec.lifecycle.timeoutSeconds", "must be an integer in 1..=86400"));
    }
    for (const field of ["streaming", "cancellation", "resumability"]) {
      checkBoolean(errors, `spec.lifecycle.${field}`, spec.lifecycle[field]);
    }
  }

  const capabilities = Array.isArray(spec.capabilities) ? spec.capabilities : [];
  const seenCapabilities = new Set();
  for (const [index, capability] of capabilities.entries()) {
    const path = `spec.capabilities[${index}]`;
    if (!isObject(capability)) {
      errors.push(pathIssue(path, "must be an object"));
      continue;
    }
    checkIdentifier(errors, `${path}.id`, capability.id);
    if (typeof capability.id === "string") {
      const normalized = capability.id.toLowerCase();
      if (seenCapabilities.has(normalized)) errors.push(pathIssue(`${path}.id`, "duplicates another capability"));
      seenCapabilities.add(normalized);
    }
    if (!EFFECTS.has(capability.effect)) errors.push(pathIssue(`${path}.effect`, "is not a supported effect class"));
    for (const field of ["inputSchema", "outputSchema", "eventSchema"]) {
      if (capability[field] !== undefined) checkIdentifier(errors, `${path}.${field}`, capability[field]);
    }
    checkBoolean(errors, `${path}.idempotencyRequired`, capability.idempotencyRequired);
    checkBoolean(errors, `${path}.verificationRequired`, capability.verificationRequired);
    if (REQUIRES_IDEMPOTENCY.has(capability.effect) && capability.idempotencyRequired !== true) {
      errors.push(pathIssue(`${path}.idempotencyRequired`, "must be true for this effect class"));
    }
    if (REQUIRES_IDEMPOTENCY.has(capability.effect) && governance.idempotency === "unsupported") {
      errors.push(pathIssue("spec.governance.idempotency", "cannot be unsupported for this effect class"));
    }
    if (REQUIRES_VERIFICATION.has(capability.effect) && capability.verificationRequired !== true) {
      errors.push(pathIssue(`${path}.verificationRequired`, "must be true for this effect class"));
    }
    if (REQUIRES_VERIFICATION.has(capability.effect) && governance.verification === "unsupported") {
      errors.push(pathIssue("spec.governance.verification", "cannot be unsupported for this effect class"));
    }
    if (capability.effect !== "pure" && spec.governance?.receipts === false) {
      errors.push(pathIssue("spec.governance.receipts", "must be true for non-pure capabilities"));
    }
  }

  const permissions = isObject(spec.permissions) ? spec.permissions : {};
  for (const field of ["network", "secrets", "companyScopes", "filesystem", "processes"]) {
    checkUniqueIdentifiers(errors, `spec.permissions.${field}`, permissions[field]);
  }
  return errors;
}

export function validateEvent(event) {
  const errors = [];
  if (!isObject(event)) return ["document: must be an object"];
  if (event.schema !== EVENT_SCHEMA) errors.push(pathIssue("schema", `must be ${EVENT_SCHEMA}`));
  checkIdentifier(errors, "extensionId", event.extensionId);
  if (!nonEmpty(event.extensionVersion)) errors.push(pathIssue("extensionVersion", "must not be empty"));
  for (const field of ["companyId", "invocationId"]) {
    if (!UUID.test(event[field] ?? "")) errors.push(pathIssue(field, "must be a UUID"));
  }
  if (!Number.isInteger(event.sequence) || event.sequence < 1) errors.push(pathIssue("sequence", "must be an integer greater than zero"));
  checkIdentifier(errors, "eventType", event.eventType);
  if (!nonEmpty(event.occurredAt) || Number.isNaN(Date.parse(event.occurredAt))) errors.push(pathIssue("occurredAt", "must be an ISO date-time"));
  checkIdentifier(errors, "payloadSchema", event.payloadSchema);
  if (!hasOwn(event, "payload")) errors.push(pathIssue("payload", "is required"));
  return errors;
}

export function validateError(error) {
  const errors = [];
  if (!isObject(error)) return ["document: must be an object"];
  if (error.schema !== ERROR_SCHEMA) errors.push(pathIssue("schema", `must be ${ERROR_SCHEMA}`));
  if (!UUID.test(error.invocationId ?? "")) errors.push(pathIssue("invocationId", "must be a UUID"));
  checkIdentifier(errors, "code", error.code);
  if (!nonEmpty(error.message)) errors.push(pathIssue("message", "must not be empty"));
  checkBoolean(errors, "retryable", error.retryable);
  checkBoolean(errors, "reconciliationRequired", error.reconciliationRequired);
  if (error.reconciliationRequired === true && error.retryable === true) {
    errors.push(pathIssue("retryable", "must be false when reconciliation is required"));
  }
  return errors;
}

export function validateEffect(effect) {
  const errors = [];
  if (!isObject(effect)) return ["document: must be an object"];
  if (effect.schema !== EFFECT_SCHEMA) errors.push(pathIssue("schema", `must be ${EFFECT_SCHEMA}`));
  checkIdentifier(errors, "extensionId", effect.extensionId);
  if (!nonEmpty(effect.extensionVersion)) errors.push(pathIssue("extensionVersion", "must not be empty"));
  for (const field of ["companyId", "invocationId", "operationId"]) {
    if (!UUID.test(effect[field] ?? "")) errors.push(pathIssue(field, "must be a UUID"));
  }
  for (const field of ["taskId", "runId"]) {
    if (effect[field] !== undefined && effect[field] !== null && !UUID.test(effect[field])) {
      errors.push(pathIssue(field, "must be a UUID when present"));
    }
  }
  checkIdentifier(errors, "capability", effect.capability);
  errors.push(...validateResourceScope(effect.resource));
  if (!EFFECTS.has(effect.effect)) errors.push(pathIssue("effect", "is not a supported effect class"));
  if (!EFFECT_STATES.has(effect.state)) errors.push(pathIssue("state", "is not a supported settlement state"));
  if (!nonEmpty(effect.idempotencyKey) || effect.idempotencyKey.length > 256) {
    errors.push(pathIssue("idempotencyKey", "must contain 1..=256 characters"));
  }
  if (!SHA256.test(effect.inputDigest ?? "")) errors.push(pathIssue("inputDigest", "must be sha256:<64 hex characters>"));
  if (effect.externalReference !== undefined && effect.externalReference !== null
      && (!nonEmpty(effect.externalReference) || effect.externalReference.length > 1024)) {
    errors.push(pathIssue("externalReference", "must contain 1..=1024 characters when present"));
  }
  if (!nonEmpty(effect.occurredAt) || Number.isNaN(Date.parse(effect.occurredAt))) {
    errors.push(pathIssue("occurredAt", "must be an ISO date-time"));
  }
  if (!REQUIRES_VERIFICATION.has(effect.effect)) {
    errors.push(pathIssue("effect", "prepare/commit/verify is only valid for externally settled effects"));
  }
  for (const field of ["preparedEffect", "verification", "failure"]) {
    if (!isObject(effect[field])) errors.push(pathIssue(field, "must be an object"));
  }
  const verificationEmpty = isObject(effect.verification) && Object.keys(effect.verification).length === 0;
  const failureEmpty = isObject(effect.failure) && Object.keys(effect.failure).length === 0;
  if ((effect.state === "committed" || effect.state === "verified") && !nonEmpty(effect.externalReference)) {
    errors.push(pathIssue("externalReference", "is required after an external commit"));
  }
  if (effect.state === "prepared"
      && (effect.externalReference !== undefined && effect.externalReference !== null || !verificationEmpty || !failureEmpty)) {
    errors.push(pathIssue("state", "prepared effects cannot contain commit, verification, or failure evidence"));
  }
  if (effect.state === "committed" && (!nonEmpty(effect.externalReference) || !verificationEmpty || !failureEmpty)) {
    errors.push(pathIssue("state", "committed effects require an external reference and no terminal evidence"));
  }
  if (effect.state === "verified" && (!nonEmpty(effect.externalReference) || verificationEmpty || !failureEmpty)) {
    errors.push(pathIssue("state", "verified effects require an external reference and verification evidence"));
  }
  if (effect.state === "failed" && (!verificationEmpty || failureEmpty)) {
    errors.push(pathIssue("state", "failed effects require failure evidence and cannot claim verification"));
  }
  return errors;
}

export function validateEffectTransition(previous, next) {
  const errors = [
    ...validateEffect(previous).map((error) => `previous.${error}`),
    ...validateEffect(next).map((error) => `next.${error}`),
  ];
  if (errors.length > 0) return errors;
  const immutable = [
    "schema", "extensionId", "extensionVersion", "companyId", "taskId", "runId",
    "invocationId", "operationId", "capability", "effect", "idempotencyKey",
    "resource", "preparedEffect",
  ];
  for (const field of immutable) {
    if (canonicalJson(previous[field] ?? null) !== canonicalJson(next[field] ?? null)) {
      errors.push(pathIssue(field, "is immutable across effect transitions"));
    }
  }
  if ((previous.inputDigest ?? "").toLowerCase() !== (next.inputDigest ?? "").toLowerCase()) {
    errors.push(pathIssue("inputDigest", "is immutable across effect transitions"));
  }
  if (!EFFECT_TRANSITIONS.has(`${previous.state}:${next.state}`)) {
    errors.push(pathIssue("state", `invalid effect transition ${previous.state} -> ${next.state}`));
  }
  if (Date.parse(next.occurredAt) < Date.parse(previous.occurredAt)) {
    errors.push(pathIssue("occurredAt", "must not move backwards across a settlement transition"));
  }
  if (nonEmpty(previous.externalReference) && previous.externalReference !== next.externalReference) {
    errors.push(pathIssue("externalReference", "cannot change once supplied by the external provider"));
  }
  return errors;
}

export function validateNegotiation(document) {
  const errors = [];
  if (!isObject(document)) return ["document: must be an object"];
  if (document.schema !== NEGOTIATION_SCHEMA) errors.push(pathIssue("schema", `must be ${NEGOTIATION_SCHEMA}`));
  const isRequest = hasOwn(document, "protocolVersions") || hasOwn(document, "transport");
  if (isRequest) {
    if (!Array.isArray(document.protocolVersions) || document.protocolVersions.length === 0) {
      errors.push(pathIssue("protocolVersions", "must contain at least one protocol version"));
    } else checkUniqueIdentifiers(errors, "protocolVersions", document.protocolVersions);
    checkIdentifier(errors, "transport", document.transport);
    checkUniqueIdentifiers(errors, "requestedCapabilities", document.requestedCapabilities);
    return errors;
  }
  checkIdentifier(errors, "extensionId", document.extensionId);
  if (!nonEmpty(document.extensionVersion)) errors.push(pathIssue("extensionVersion", "must not be empty"));
  checkIdentifier(errors, "protocolVersion", document.protocolVersion);
  if (typeof document.accepted !== "boolean") errors.push(pathIssue("accepted", "must be a boolean"));
  if (!Array.isArray(document.capabilities)) {
    errors.push(pathIssue("capabilities", "must be an array"));
  } else {
    checkUniqueIdentifiers(errors, "capabilities", document.capabilities);
  }
  if (!isObject(document.features)) {
    errors.push(pathIssue("features", "must be an object"));
  } else {
    for (const field of ["streaming", "cancellation", "resumability", "dryRun", "idempotency", "artifactUpload", "prepareCommitVerify"]) {
      if (typeof document.features[field] !== "boolean") {
        errors.push(pathIssue(`features.${field}`, "must be a boolean"));
      }
    }
  }
  if (document.accepted === true && document.rejectionReason !== undefined && document.rejectionReason !== null) {
    errors.push(pathIssue("rejectionReason", "must be absent when negotiation is accepted"));
  }
  if (document.accepted === false && !nonEmpty(document.rejectionReason)) {
    errors.push(pathIssue("rejectionReason", "is required when negotiation is rejected"));
  }
  return errors;
}

export function validateLifecycle(document) {
  const errors = [];
  if (!isObject(document)) return ["document: must be an object"];
  if (document.schema !== LIFECYCLE_SCHEMA) errors.push(pathIssue("schema", `must be ${LIFECYCLE_SCHEMA}`));
  if (!UUID.test(document.requestId ?? "")) errors.push(pathIssue("requestId", "must be a UUID"));
  if (!LIFECYCLE_METHODS.has(document.method)) errors.push(pathIssue("method", "is not a supported lifecycle method"));
  checkIdentifier(errors, "extensionId", document.extensionId);
  if (!nonEmpty(document.extensionVersion)) errors.push(pathIssue("extensionVersion", "must not be empty"));
  if (INVOCATION_LIFECYCLE_METHODS.has(document.method) && !UUID.test(document.invocationId ?? "")) {
    errors.push(pathIssue("invocationId", "must be a UUID for this lifecycle method"));
  }
  if (!hasOwn(document, "payload")) errors.push(pathIssue("payload", "is required"));

  const isResponse = hasOwn(document, "accepted") || hasOwn(document, "terminal") || hasOwn(document, "error");
  if (isResponse) {
    if (typeof document.accepted !== "boolean") errors.push(pathIssue("accepted", "must be a boolean"));
    if (document.terminal !== undefined && typeof document.terminal !== "boolean") {
      errors.push(pathIssue("terminal", "must be a boolean"));
    }
    if (document.accepted === true && document.error !== undefined && document.error !== null) {
      errors.push(pathIssue("error", "must be absent when accepted"));
    }
    if (document.accepted === false && (document.error === undefined || document.error === null)) {
      errors.push(pathIssue("error", "is required when rejected"));
    }
  }
  return errors;
}

function validateExtensionPolicyInput(document) {
  const errors = [];
  if (!isObject(document)) return ["document: must be an object"];
  for (const field of Object.keys(document)) {
    if (!POLICY_INPUT_ALLOWED_FIELDS.has(field)) {
      errors.push(pathIssue(field, "unknown policy input field is not permitted"));
    }
  }
  if (document.schema !== POLICY_INPUT_SCHEMA) {
    errors.push(pathIssue("schema", `must be ${POLICY_INPUT_SCHEMA}`));
  }
  for (const field of ["companyId", "invocationId", "operationId"]) {
    if (!UUID.test(document[field] ?? "")) errors.push(pathIssue(field, "must be a UUID"));
  }
  for (const field of ["taskId", "runId"]) {
    if (document[field] !== undefined && document[field] !== null && !UUID.test(document[field])) {
      errors.push(pathIssue(field, "must be a UUID when present"));
    }
  }
  for (const field of ["extensionId", "extensionVersion", "capability"]) {
    checkBoundedIdentifier(errors, field, document[field]);
  }
  for (const field of [
    "idempotencyKeyDigest", "effectInputDigest", "preparedEffectDigest", "effectEnvelopeDigest",
    "tenantPolicyDigest",
  ]) {
    if (!SHA256.test(document[field] ?? "")) errors.push(pathIssue(field, "must be sha256:<64 hex characters>"));
  }
  if (!Number.isSafeInteger(document.tenantPolicyStateVersion)
      || document.tenantPolicyStateVersion < 1) {
    errors.push(pathIssue("tenantPolicyStateVersion", "must be a positive safe integer"));
  }
  if (document.taskAuthorityDigest !== undefined
      && !SHA256.test(document.taskAuthorityDigest)) {
    errors.push(pathIssue("taskAuthorityDigest", "must be sha256:<64 hex characters> when present"));
  }
  if (!EFFECTS.has(document.effect)) errors.push(pathIssue("effect", "is not a supported effect class"));
  errors.push(...validateResourceScope(document.resource));
  for (const field of ["coreDecision", "tenantDecision", "extensionRequirement", "taskDecision"]) {
    if (!AUTHORITATIVE_POLICY_DECISIONS.has(document[field])) {
      errors.push(pathIssue(field, "is not an authoritative policy decision"));
    }
  }
  return errors;
}

export function validateExtensionPolicyAdvice(document, expectedInputDigest) {
  const errors = [];
  if (!isObject(document)) return ["document: must be an object"];
  for (const field of Object.keys(document)) {
    if (!POLICY_ADVICE_ALLOWED_FIELDS.has(field)) {
      errors.push(pathIssue(field, "unknown policy advice field is not permitted"));
    }
  }
  if (document.schema !== POLICY_ADVICE_SCHEMA) {
    errors.push(pathIssue("schema", `must be ${POLICY_ADVICE_SCHEMA}`));
  }
  for (const field of ["policyExtensionId", "policyExtensionVersion"]) {
    checkBoundedIdentifier(errors, field, document[field]);
  }
  if (!SHA256.test(document.inputDigest ?? "")) {
    errors.push(pathIssue("inputDigest", "must be sha256:<64 hex characters>"));
  } else if (expectedInputDigest !== undefined && document.inputDigest !== expectedInputDigest) {
    errors.push(pathIssue("inputDigest", "must match the exact canonical policy input"));
  }
  if (!EXTENSION_POLICY_ADVICE_DECISIONS.has(document.decision)) {
    errors.push(pathIssue("decision", "must abstain, require human approval, or deny"));
  }
  if (!Array.isArray(document.reasonCodes) || document.reasonCodes.length > 32) {
    errors.push(pathIssue("reasonCodes", "must be an array with at most 32 entries"));
  } else {
    const reasons = new Set();
    for (const [index, reason] of document.reasonCodes.entries()) {
      checkBoundedIdentifier(errors, `reasonCodes[${index}]`, reason);
      if (typeof reason === "string") {
        const normalized = reason.toLowerCase();
        if (reasons.has(normalized)) errors.push(pathIssue("reasonCodes", `duplicate value '${reason}'`));
        reasons.add(normalized);
      }
    }
    if (document.decision === "abstain" && document.reasonCodes.length !== 0) {
      errors.push(pathIssue("reasonCodes", "must be empty when advice abstains"));
    }
    if ((document.decision === "require_human_approval" || document.decision === "deny")
        && document.reasonCodes.length === 0) {
      errors.push(pathIssue("reasonCodes", "must explain restrictive advice"));
    }
  }
  return errors;
}

export function composeExtensionPolicy(input, humanDecision, advice) {
  const errors = validateExtensionPolicyInput(input);
  if (!HUMAN_POLICY_DECISIONS.has(humanDecision)) {
    errors.push(pathIssue("humanDecision", "is not a human policy decision"));
  }
  if (!Array.isArray(advice) || advice.length > 64) {
    errors.push(pathIssue("advice", "must be an array with at most 64 entries"));
    return { errors, result: null };
  }
  const inputDigest = extensionPolicyInputDigest(input);
  const sortedAdvice = advice.map((item) => ({
    ...item,
    reasonCodes: Array.isArray(item?.reasonCodes) ? [...item.reasonCodes].sort() : item?.reasonCodes,
  })).sort((left, right) => {
    const leftIdentity = `${left.policyExtensionId ?? ""}\u0000${left.policyExtensionVersion ?? ""}`;
    const rightIdentity = `${right.policyExtensionId ?? ""}\u0000${right.policyExtensionVersion ?? ""}`;
    return leftIdentity < rightIdentity ? -1 : leftIdentity > rightIdentity ? 1 : 0;
  });
  const identities = new Set();
  for (const [index, item] of sortedAdvice.entries()) {
    errors.push(...validateExtensionPolicyAdvice(item, inputDigest).map((error) => `advice[${index}].${error}`));
    const identity = `${item.policyExtensionId ?? ""}\u0000${item.policyExtensionVersion ?? ""}`.toLowerCase();
    if (identities.has(identity)) errors.push(pathIssue("advice", "contains a duplicate policy extension identity"));
    identities.add(identity);
  }
  if (errors.length > 0) return { errors, result: null };

  const authoritative = [
    ["core", input.coreDecision],
    ["tenant", input.tenantDecision],
    ["extension", input.extensionRequirement],
    ["task", input.taskDecision],
  ];
  const denied = authoritative.some(([, decision]) => decision === "deny")
    || sortedAdvice.some((item) => item.decision === "deny")
    || humanDecision === "denied";
  const approvalRequired = authoritative.some(([, decision]) => decision === "require_human_approval")
    || sortedAdvice.some((item) => item.decision === "require_human_approval");
  const decision = denied ? "deny"
    : approvalRequired && humanDecision !== "approved" ? "require_human_approval"
      : "allow";
  const contributors = authoritative
    .filter(([, item]) => item !== "allow")
    .map(([source]) => source);
  contributors.push(...sortedAdvice.map((item) => `policy:${item.policyExtensionId}@${item.policyExtensionVersion}`));
  if (humanDecision !== "not_required") contributors.push("human");
  const reasonCodes = [...new Set(sortedAdvice.flatMap((item) => item.reasonCodes))].sort();
  return {
    errors: [],
    result: {
      schema: POLICY_RESULT_SCHEMA,
      decision,
      humanDecision,
      inputDigest,
      adviceDigest: canonicalDigest(sortedAdvice),
      contributors,
      reasonCodes,
    },
  };
}

export function validateTelemetry(document) {
  const errors = [];
  if (!isObject(document)) return ["document: must be an object"];
  for (const field of Object.keys(document)) {
    if (TELEMETRY_ALLOWED_FIELDS.has(field)) continue;
    if (SECRET_SHAPED_FIELD.test(field)) {
      errors.push(pathIssue(field, "secret-shaped and raw evidence fields are not permitted"));
    } else {
      errors.push(pathIssue(field, "unknown field is not permitted"));
    }
  }
  if (document.schema !== TELEMETRY_SCHEMA) {
    errors.push(pathIssue("schema", `must be ${TELEMETRY_SCHEMA}`));
  }
  for (const field of ["eventId", "companyId", "invocationId"]) {
    if (!UUID.test(document[field] ?? "")) errors.push(pathIssue(field, "must be a UUID"));
  }
  if (document.taskId !== undefined && document.taskId !== null && !UUID.test(document.taskId)) {
    errors.push(pathIssue("taskId", "must be a UUID when present"));
  }
  if (!UUID.test(document.runId ?? "")) {
    errors.push(pathIssue("runId", "must be a UUID"));
  }
  checkBoundedIdentifier(errors, "extensionId", document.extensionId);
  if (typeof document.extensionVersion !== "string" || !/^[!-~]{1,256}$/.test(document.extensionVersion)) {
    errors.push(pathIssue("extensionVersion", "must contain 1..=256 printable non-whitespace ASCII bytes"));
  }
  checkBoundedIdentifier(errors, "capability", document.capability);
  if (!EFFECTS.has(document.effect)) errors.push(pathIssue("effect", "is not a supported effect class"));
  if (!TELEMETRY_EVENT_TYPES.has(document.eventType)) {
    errors.push(pathIssue("eventType", "is not a supported extension telemetry event"));
  }
  if (!TELEMETRY_ROUTING_MODES.has(document.routingMode)) {
    errors.push(pathIssue("routingMode", "is not a supported governed routing mode"));
  }
  if (!TELEMETRY_TERMINAL_STATUSES.has(document.terminalStatus)) {
    errors.push(pathIssue("terminalStatus", "is not a supported terminal status"));
  }
  if (!TELEMETRY_VERIFIER_STATUSES.has(document.verifierStatus)) {
    errors.push(pathIssue("verifierStatus", "is not a supported verifier status"));
  }
  for (const [field, minimum] of [["sequence", 1], ["attempt", 1], ["latencyMicros", 0],
    ["costMicrounits", 0], ["retryCount", 0], ["humanInterventionCount", 0]]) {
    checkSafeInteger(errors, field, document[field]);
    if (Number.isSafeInteger(document[field]) && document[field] < minimum) {
      errors.push(pathIssue(field, `must be at least ${minimum}`));
    }
  }
  if (document.qualityMillis !== undefined && document.qualityMillis !== null) {
    checkSafeInteger(errors, "qualityMillis", document.qualityMillis, 1000);
  }
  if (!isRfc3339DateTime(document.occurredAt)) {
    errors.push(pathIssue("occurredAt", "must be an RFC 3339 date-time string"));
  }
  for (const field of ["contextDigest", "trajectoryDigest"]) {
    if (!SHA256.test(document[field] ?? "")) {
      errors.push(pathIssue(field, "must be sha256:<64 hex characters>"));
    }
  }
  for (const field of ["correctionDigest", "verifierEvidenceDigest"]) {
    if (document[field] !== undefined && document[field] !== null && !SHA256.test(document[field])) {
      errors.push(pathIssue(field, "must be sha256:<64 hex characters> when present"));
    }
  }

  const terminalByEvent = {
    invocation_completed: new Set(["succeeded"]),
    invocation_failed: new Set(["failed", "reconciliation_required"]),
    invocation_cancelled: new Set(["cancelled"]),
    verification_completed: new Set(["succeeded", "failed", "reconciliation_required"]),
  };
  const allowedTerminal = terminalByEvent[document.eventType] ?? new Set(["non_terminal"]);
  if (!allowedTerminal.has(document.terminalStatus)) {
    errors.push(pathIssue("terminalStatus", `is inconsistent with ${document.eventType ?? "the event type"}`));
  }
  if (document.terminalStatus === "failed" || document.terminalStatus === "cancelled"
      || document.terminalStatus === "reconciliation_required" || document.eventType === "capability_denied") {
    checkBoundedIdentifier(errors, "failureCode", document.failureCode);
  } else if (document.failureCode !== undefined && document.failureCode !== null) {
    errors.push(pathIssue("failureCode", "is permitted only for a denial or non-success terminal status"));
  }
  if (document.verifierStatus === "passed" || document.verifierStatus === "failed"
      || document.verifierStatus === "inconclusive") {
    if (!SHA256.test(document.verifierEvidenceDigest ?? "")) {
      errors.push(pathIssue("verifierEvidenceDigest", "is required for a completed verifier result"));
    }
  } else if (document.verifierEvidenceDigest !== undefined && document.verifierEvidenceDigest !== null) {
    errors.push(pathIssue("verifierEvidenceDigest", "requires a completed verifier result"));
  }
  if (document.eventType === "verification_completed"
      && (document.verifierStatus === "not_run" || document.verifierStatus === "pending")) {
    errors.push(pathIssue("verifierStatus", "must be completed for verification_completed"));
  }
  return errors;
}


function validateProviderFeatures(features, path) {
  const errors = [];
  if (!isObject(features)) return [pathIssue(path, "must be an object")];
  for (const field of ["streaming", "cancellation", "resumability", "dryRun", "idempotency", "artifactUpload", "prepareCommitVerify"]) {
    if (typeof features[field] !== "boolean") errors.push(pathIssue(`${path}.${field}`, "must be a boolean"));
  }
  return errors;
}

function validateProviderRank(rank, path) {
  const errors = [];
  if (!isObject(rank)) return [pathIssue(path, "must be an object")];
  checkSafeInteger(errors, `${path}.tenantPreferenceRank`, rank.tenantPreferenceRank);
  checkSafeInteger(errors, `${path}.qualityMillis`, rank.qualityMillis, 1000);
  checkSafeInteger(errors, `${path}.estimatedCostMicrounits`, rank.estimatedCostMicrounits);
  return errors;
}

function validateProviderCandidate(candidate, path) {
  const errors = [];
  if (!isObject(candidate)) return [pathIssue(path, "must be an object")];
  checkBoundedIdentifier(errors, `${path}.extensionId`, candidate.extensionId);
  if (typeof candidate.extensionVersion !== "string" || !/^[!-~]{1,256}$/.test(candidate.extensionVersion)) {
    errors.push(pathIssue(`${path}.extensionVersion`, "must contain 1..=256 printable non-whitespace ASCII bytes"));
  }
  if (!PROVIDER_ADMISSION_STATES.has(candidate.admissionStatus)) {
    errors.push(pathIssue(`${path}.admissionStatus`, "is not a supported admission state"));
  }
  if (typeof candidate.tenantEnabled !== "boolean") errors.push(pathIssue(`${path}.tenantEnabled`, "must be a boolean"));
  checkUniqueIdentifiers(errors, `${path}.policyDenials`, candidate.policyDenials);
  checkBoundedIdentifier(errors, `${path}.capability`, candidate.capability);
  if (!EFFECTS.has(candidate.effect)) errors.push(pathIssue(`${path}.effect`, "is not a supported effect class"));
  if (candidate.resources !== undefined && !Array.isArray(candidate.resources)) {
    errors.push(pathIssue(`${path}.resources`, "must be an array"));
  } else {
    const seen = new Set();
    for (const [index, resource] of (candidate.resources ?? []).entries()) {
      errors.push(...validateResourceScope(resource, `${path}.resources[${index}]`));
      const canonical = canonicalJson(resource);
      if (seen.has(canonical)) errors.push(pathIssue(`${path}.resources`, "contains a duplicate scope"));
      seen.add(canonical);
    }
  }
  checkBoundedIdentifier(errors, `${path}.residency`, candidate.residency);
  if (!PROVIDER_HEALTH_STATES.has(candidate.healthStatus)) {
    errors.push(pathIssue(`${path}.healthStatus`, "is not a supported health state"));
  }
  if (Number.isNaN(Date.parse(candidate.healthObservedAt))) {
    errors.push(pathIssue(`${path}.healthObservedAt`, "must be an ISO date-time"));
  }
  errors.push(...validateProviderFeatures(candidate.features, `${path}.features`));
  checkSafeInteger(errors, `${path}.tenantPreferenceRank`, candidate.tenantPreferenceRank);
  checkSafeInteger(errors, `${path}.qualityMillis`, candidate.qualityMillis, 1000);
  checkSafeInteger(errors, `${path}.estimatedCostMicrounits`, candidate.estimatedCostMicrounits);
  return errors;
}

const compareScalar = (left, right) => left < right ? -1 : left > right ? 1 : 0;
const compareProviderRank = (left, right) => compareScalar(left.rank.tenantPreferenceRank, right.rank.tenantPreferenceRank)
  || compareScalar(right.rank.qualityMillis, left.rank.qualityMillis)
  || compareScalar(left.rank.estimatedCostMicrounits, right.rank.estimatedCostMicrounits)
  || compareScalar(left.extensionId, right.extensionId)
  || compareScalar(left.extensionVersion, right.extensionVersion);

export function validateProviderResolution(document) {
  const errors = [];
  if (!isObject(document)) return ["document: must be an object"];
  if (document.schema !== PROVIDER_RESOLUTION_SCHEMA) {
    errors.push(pathIssue("schema", `must be ${PROVIDER_RESOLUTION_SCHEMA}`));
  }
  if (!UUID.test(document.companyId ?? "")) errors.push(pathIssue("companyId", "must be a UUID"));
  checkBoundedIdentifier(errors, "capability", document.capability);
  if (!EFFECTS.has(document.effect)) errors.push(pathIssue("effect", "is not a supported effect class"));
  errors.push(...validateResourceScope(document.resource));
  if (Number.isNaN(Date.parse(document.resolvedAt))) errors.push(pathIssue("resolvedAt", "must be an ISO date-time"));
  if (!SHA256.test(document.policyDigest ?? "")) errors.push(pathIssue("policyDigest", "must be sha256:<64 hex characters>"));

  const isRequest = hasOwn(document, "constraints") || hasOwn(document, "candidates");
  if (isRequest) {
    const constraints = document.constraints;
    if (!isObject(constraints)) {
      errors.push(pathIssue("constraints", "must be an object"));
    } else {
      if (!Array.isArray(constraints.allowedResidencies) || constraints.allowedResidencies.length === 0) {
        errors.push(pathIssue("constraints.allowedResidencies", "must contain an explicit allow-list"));
      } else {
        checkUniqueIdentifiers(errors, "constraints.allowedResidencies", constraints.allowedResidencies);
      }
      if (!Array.isArray(constraints.acceptedHealth) || constraints.acceptedHealth.length === 0) {
        errors.push(pathIssue("constraints.acceptedHealth", "must contain at least one health state"));
      } else {
        const seen = new Set();
        for (const [index, health] of constraints.acceptedHealth.entries()) {
          if (!PROVIDER_HEALTH_STATES.has(health)) errors.push(pathIssue(`constraints.acceptedHealth[${index}]`, "is not supported"));
          if (seen.has(health)) errors.push(pathIssue("constraints.acceptedHealth", `duplicate value '${health}'`));
          seen.add(health);
        }
      }
      if (!Number.isInteger(constraints.maxHealthAgeSeconds)
          || constraints.maxHealthAgeSeconds < 1 || constraints.maxHealthAgeSeconds > 86400) {
        errors.push(pathIssue("constraints.maxHealthAgeSeconds", "must be in 1..=86400"));
      }
      if (constraints.requiredFeatures !== undefined && !Array.isArray(constraints.requiredFeatures)) {
        errors.push(pathIssue("constraints.requiredFeatures", "must be an array"));
      } else {
        const seen = new Set();
        for (const [index, feature] of (constraints.requiredFeatures ?? []).entries()) {
          if (!PROVIDER_FEATURES.has(feature)) errors.push(pathIssue(`constraints.requiredFeatures[${index}]`, "is not supported"));
          if (seen.has(feature)) errors.push(pathIssue("constraints.requiredFeatures", `duplicate value '${feature}'`));
          seen.add(feature);
        }
      }
      if (constraints.maxEstimatedCostMicrounits !== undefined) {
        checkSafeInteger(errors, "constraints.maxEstimatedCostMicrounits", constraints.maxEstimatedCostMicrounits);
      }
      if (constraints.minimumQualityMillis !== undefined) {
        checkSafeInteger(errors, "constraints.minimumQualityMillis", constraints.minimumQualityMillis, 1000);
      }
    }
    if (!Array.isArray(document.candidates)) {
      errors.push(pathIssue("candidates", "must be an array"));
    } else {
      const identities = new Set();
      for (const [index, candidate] of document.candidates.entries()) {
        errors.push(...validateProviderCandidate(candidate, `candidates[${index}]`));
        if (isObject(candidate) && typeof candidate.extensionId === "string" && typeof candidate.extensionVersion === "string") {
          const identity = `${candidate.extensionId.toLowerCase()}\u0000${candidate.extensionVersion}`;
          if (identities.has(identity)) errors.push(pathIssue("candidates", `duplicate provider '${candidate.extensionId}@${candidate.extensionVersion}'`));
          identities.add(identity);
        }
      }
    }
    return errors;
  }

  if (document.status !== "selected" && document.status !== "no_eligible_provider") {
    errors.push(pathIssue("status", "must be selected or no_eligible_provider"));
  }
  if (!Array.isArray(document.considered)) {
    errors.push(pathIssue("considered", "must be an array"));
    return errors;
  }
  let previousIdentity;
  const identities = new Set();
  const selectedConsiderations = [];
  const eligible = [];
  for (const [index, consideration] of document.considered.entries()) {
    const path = `considered[${index}]`;
    if (!isObject(consideration)) {
      errors.push(pathIssue(path, "must be an object"));
      continue;
    }
    checkBoundedIdentifier(errors, `${path}.extensionId`, consideration.extensionId);
    if (typeof consideration.extensionVersion !== "string" || !/^[!-~]{1,256}$/.test(consideration.extensionVersion)) {
      errors.push(pathIssue(`${path}.extensionVersion`, "must contain 1..=256 printable non-whitespace ASCII bytes"));
    }
    errors.push(...validateProviderRank(consideration.rank, `${path}.rank`));
    if (typeof consideration.eligible !== "boolean") errors.push(pathIssue(`${path}.eligible`, "must be a boolean"));
    if (typeof consideration.selected !== "boolean") errors.push(pathIssue(`${path}.selected`, "must be a boolean"));
    if (!Array.isArray(consideration.rejections)) {
      errors.push(pathIssue(`${path}.rejections`, "must be an array"));
    } else {
      for (const [rejectionIndex, rejection] of consideration.rejections.entries()) {
        const rejectionPath = `${path}.rejections[${rejectionIndex}]`;
        if (!isObject(rejection) || !PROVIDER_REJECTION_CODES.has(rejection.code)) {
          errors.push(pathIssue(`${rejectionPath}.code`, "is not a supported rejection code"));
        }
        if (isObject(rejection) && rejection.detail !== undefined && !nonEmpty(rejection.detail)) {
          errors.push(pathIssue(`${rejectionPath}.detail`, "must not be empty"));
        }
      }
      if (consideration.eligible !== (consideration.rejections.length === 0)) {
        errors.push(pathIssue(`${path}.eligible`, "must equal whether the rejection set is empty"));
      }
    }
    if (consideration.selected === true) selectedConsiderations.push(consideration);
    if (consideration.eligible === true) eligible.push(consideration);
    if (typeof consideration.extensionId === "string" && typeof consideration.extensionVersion === "string") {
      const identity = `${consideration.extensionId}\u0000${consideration.extensionVersion}`;
      const normalizedIdentity = `${consideration.extensionId.toLowerCase()}\u0000${consideration.extensionVersion}`;
      if (identities.has(normalizedIdentity)) errors.push(pathIssue("considered", "contains a duplicate provider"));
      identities.add(normalizedIdentity);
      if (previousIdentity !== undefined && previousIdentity >= identity) {
        errors.push(pathIssue("considered", "must be strictly sorted by extension ID and version"));
      }
      previousIdentity = identity;
    }
  }
  const expected = eligible.sort(compareProviderRank)[0];
  const marked = selectedConsiderations[0];
  if (selectedConsiderations.length > 1
      || (expected === undefined) !== (marked === undefined)
      || (expected && marked && (expected.extensionId !== marked.extensionId || expected.extensionVersion !== marked.extensionVersion))) {
    errors.push(pathIssue("considered[].selected", "must identify the deterministic best eligible rank"));
  }
  if (document.status === "selected") {
    if (!isObject(document.selected)) {
      errors.push(pathIssue("selected", "is required for selected status"));
    } else {
      checkBoundedIdentifier(errors, "selected.extensionId", document.selected.extensionId);
      if (typeof document.selected.extensionVersion !== "string" || !/^[!-~]{1,256}$/.test(document.selected.extensionVersion)) {
        errors.push(pathIssue("selected.extensionVersion", "must contain 1..=256 printable non-whitespace ASCII bytes"));
      }
      errors.push(...validateProviderRank(document.selected.rank, "selected.rank"));
      if (!marked || document.selected.extensionId !== marked.extensionId
          || document.selected.extensionVersion !== marked.extensionVersion
          || canonicalJson(document.selected.rank) !== canonicalJson(marked.rank)) {
        errors.push(pathIssue("selected", "must match the selected consideration identity and rank"));
      }
    }
  } else if (document.selected !== undefined || marked !== undefined) {
    errors.push(pathIssue("selected", "must be absent when no provider is eligible"));
  }
  return errors;
}

function usage() {
  return "usage: node scripts/hsm-extension-conformance.mjs [--manifest|--token|--invocation|--event|--error|--effect|--negotiation|--lifecycle|--provider-resolution|--telemetry] <json-file>";
}

function main(argv) {
  let kind = "manifest";
  let file;
  if (argv[0] === "--token" || argv[0] === "--invocation" || argv[0] === "--event" || argv[0] === "--error" || argv[0] === "--effect" || argv[0] === "--negotiation" || argv[0] === "--lifecycle" || argv[0] === "--provider-resolution" || argv[0] === "--telemetry" || argv[0] === "--manifest") {
    kind = argv[0].slice(2);
    file = argv[1];
  } else {
    file = argv[0];
  }
  if (!file) {
    console.error(usage());
    return 2;
  }
  let document;
  try {
    document = JSON.parse(readFileSync(resolve(file), "utf8"));
  } catch (error) {
    console.log(JSON.stringify({ schema: "hsm.extension.conformance.v1", kind, ok: false, errors: [`document: ${error.message}`] }, null, 2));
    return 1;
  }
  const validator = kind === "token" ? validateCapabilityToken : kind === "invocation" ? validateInvocation : kind === "event" ? validateEvent : kind === "error" ? validateError : kind === "effect" ? validateEffect : kind === "negotiation" ? validateNegotiation : kind === "lifecycle" ? validateLifecycle : kind === "provider-resolution" ? validateProviderResolution : kind === "telemetry" ? validateTelemetry : validateManifest;
  const errors = validator(document);
  console.log(JSON.stringify({ schema: "hsm.extension.conformance.v1", kind, file, ok: errors.length === 0, errors }, null, 2));
  return errors.length === 0 ? 0 : 1;
}

const isMain = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) process.exitCode = main(process.argv.slice(2));
