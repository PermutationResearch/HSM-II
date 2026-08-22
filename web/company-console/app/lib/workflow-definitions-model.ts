type JsonPrimitive = string | number | boolean | null;
type JsonValue = JsonPrimitive | JsonObject | JsonValue[];
type JsonObject = { [key: string]: JsonValue };

function isJsonObject(value: JsonValue): value is JsonObject {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isJsonString(value: JsonValue): value is string {
  return typeof value === "string";
}

function isJsonNumber(value: JsonValue): value is number {
  return typeof value === "number";
}

export type WorkflowDefinitionSummary = {
  id: string;
  slug: string;
  name: string;
  description?: string;
  latestVersion: number;
  latestVersionId: string;
  definitionHash: string;
  promotionStatus: string;
  archivedAt?: string;
};

export type WorkflowDefinitionVersionSummary = {
  id: string;
  version: number;
  predecessorId?: string;
  sourceHash: string;
  definitionHash: string;
  createdAt: string;
  createdBy: string;
  provenance: JsonObject;
  promotionStatus: string;
};

export type WorkflowDefinitionDetail = {
  id: string;
  slug: string;
  createdAt: string;
  createdBy: string;
  archivedAt?: string;
  archivedBy?: string;
  versions: WorkflowDefinitionVersionSummary[];
};

export type WorkflowDefinitionVersion = {
  id: string;
  definitionId: string;
  version: number;
  predecessorId?: string;
  source: string;
  sourceHash: string;
  definitionHash: string;
  compiledIr: JsonObject;
  provenance: JsonObject;
  createdAt: string;
  createdBy: string;
  promotionEvents: Array<{
    id: string;
    sequence: number;
    status: string;
    evidence: JsonObject;
    createdAt: string;
    createdBy: string;
  }>;
};

export type WorkflowDefinitionDiff = {
  definitionId: string;
  leftVersion: number;
  rightVersion: number;
  changed: boolean;
  changes: Array<{ path: string; left: JsonValue | undefined; right: JsonValue | undefined }>;
};

function record(value: JsonValue, label: string): JsonObject {
  if (!isJsonObject(value)) {
    throw new Error(`Workflow catalog returned malformed ${label}.`);
  }
  return value;
}

function string(value: JsonValue | undefined, label: string): string {
  if (value === undefined || !isJsonString(value) || value.length === 0) {
    throw new Error(`Workflow catalog returned malformed ${label}.`);
  }
  return value;
}

function number(value: JsonValue | undefined, label: string): number {
  if (value === undefined || !isJsonNumber(value) || !Number.isInteger(value) || value < 1) {
    throw new Error(`Workflow catalog returned malformed ${label}.`);
  }
  return value;
}

function optionalString(value: JsonValue | undefined): string | undefined {
  return value !== undefined && isJsonString(value) && value.length > 0 ? value : undefined;
}

function parseSummary(value: JsonValue): WorkflowDefinitionSummary {
  const row = record(value, "definition summary");
  const summary: WorkflowDefinitionSummary = {
    id: string(row.id, "definition id"),
    slug: string(row.slug, "definition slug"),
    name: string(row.name, "definition name"),
    latestVersion: number(row.latestVersion, "latest version"),
    latestVersionId: string(row.latestVersionId, "latest version id"),
    definitionHash: string(row.definitionHash, "definition hash"),
    promotionStatus: optionalString(row.promotionStatus) ?? "draft",
  };
  const description = optionalString(row.description);
  const archivedAt = optionalString(row.archivedAt);
  if (description !== undefined) summary.description = description;
  if (archivedAt !== undefined) summary.archivedAt = archivedAt;
  return summary;
}

function parseVersionSummary(value: JsonValue): WorkflowDefinitionVersionSummary {
  const row = record(value, "version summary");
  const summary: WorkflowDefinitionVersionSummary = {
    id: string(row.id, "version id"),
    version: number(row.version, "version"),
    sourceHash: string(row.sourceHash, "source hash"),
    definitionHash: string(row.definitionHash, "definition hash"),
    createdAt: string(row.createdAt, "created at"),
    createdBy: string(row.createdBy, "created by"),
    provenance: record(row.provenance ?? {}, "provenance"),
    promotionStatus: optionalString(row.promotionStatus) ?? "draft",
  };
  const predecessorId = optionalString(row.predecessorId);
  if (predecessorId !== undefined) summary.predecessorId = predecessorId;
  return summary;
}

export function parseWorkflowDefinitionsPayload(payload: JsonValue): WorkflowDefinitionSummary[] {
  const body = record(payload, "response");
  if (!Array.isArray(body.definitions)) {
    throw new Error("Workflow catalog returned malformed definitions.");
  }
  return body.definitions.map(parseSummary);
}

export function parseWorkflowDefinitionPayload(payload: JsonValue): WorkflowDefinitionDetail {
  const body = record(payload, "response");
  const row = record(body.definition, "definition");
  if (!Array.isArray(row.versions)) {
    throw new Error("Workflow catalog returned malformed versions.");
  }
  const definition: WorkflowDefinitionDetail = {
    id: string(row.id, "definition id"),
    slug: string(row.slug, "definition slug"),
    createdAt: string(row.createdAt, "created at"),
    createdBy: string(row.createdBy, "created by"),
    versions: row.versions.map(parseVersionSummary),
  };
  const archivedAt = optionalString(row.archivedAt);
  const archivedBy = optionalString(row.archivedBy);
  if (archivedAt !== undefined) definition.archivedAt = archivedAt;
  if (archivedBy !== undefined) definition.archivedBy = archivedBy;
  return definition;
}

export function parseWorkflowDefinitionVersionPayload(payload: JsonValue): WorkflowDefinitionVersion {
  const body = record(payload, "response");
  const row = record(body.version, "version");
  if (!Array.isArray(row.promotionEvents)) {
    throw new Error("Workflow catalog returned malformed promotion events.");
  }
  const version: WorkflowDefinitionVersion = {
    id: string(row.id, "version id"),
    definitionId: string(row.definitionId, "definition id"),
    version: number(row.version, "version"),
    source: string(row.source, "source"),
    sourceHash: string(row.sourceHash, "source hash"),
    definitionHash: string(row.definitionHash, "definition hash"),
    compiledIr: record(row.compiledIr, "compiled IR"),
    provenance: record(row.provenance ?? {}, "provenance"),
    createdAt: string(row.createdAt, "created at"),
    createdBy: string(row.createdBy, "created by"),
    promotionEvents: row.promotionEvents.map((value) => {
      const event = record(value, "promotion event");
      return {
        id: string(event.id, "promotion event id"),
        sequence: number(event.sequence, "promotion event sequence"),
        status: string(event.status, "promotion status"),
        evidence: record(event.evidence ?? {}, "promotion evidence"),
        createdAt: string(event.createdAt, "promotion time"),
        createdBy: string(event.createdBy, "promotion actor"),
      };
    }),
  };
  const predecessorId = optionalString(row.predecessorId);
  if (predecessorId !== undefined) version.predecessorId = predecessorId;
  return version;
}

export function parseWorkflowDefinitionDiffPayload(payload: JsonValue): WorkflowDefinitionDiff {
  const body = record(payload, "response");
  if (!Array.isArray(body.changes)) {
    throw new Error("Workflow catalog returned malformed diff changes.");
  }
  return {
    definitionId: string(body.definitionId, "definition id"),
    leftVersion: number(body.leftVersion, "left version"),
    rightVersion: number(body.rightVersion, "right version"),
    changed: body.changed === true,
    changes: body.changes.map((value) => {
      const change = record(value, "diff change");
      return {
        path: change.path !== undefined && isJsonString(change.path) ? change.path : "",
        left: change.left,
        right: change.right,
      };
    }),
  };
}
