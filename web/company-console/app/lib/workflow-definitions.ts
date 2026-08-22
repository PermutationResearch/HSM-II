import { companyOsUrl } from "./company-api-url";
import { isJsonObject, isJsonString, type JsonObject, type JsonValue } from "./json-value";
import {
  parseWorkflowDefinitionDiffPayload,
  parseWorkflowDefinitionPayload,
  parseWorkflowDefinitionsPayload,
  parseWorkflowDefinitionVersionPayload,
} from "./workflow-definitions-model";
import type {
  WorkflowDefinitionDetail,
  WorkflowDefinitionDiff,
  WorkflowDefinitionSummary,
  WorkflowDefinitionVersion,
} from "./workflow-definitions-model";

export type {
  WorkflowDefinitionDetail,
  WorkflowDefinitionDiff,
  WorkflowDefinitionSummary,
  WorkflowDefinitionVersion,
  WorkflowDefinitionVersionSummary,
} from "./workflow-definitions-model";

function record(value: JsonValue): JsonObject {
  if (!isJsonObject(value)) {
    throw new Error("Workflow catalog returned malformed response.");
  }
  return value;
}

async function getJson(url: string, signal?: AbortSignal): Promise<JsonObject> {
  const response = await fetch(url, { signal });
  const payload: JsonValue = await response.json().catch(() => null);
  if (!response.ok) {
    const body = isJsonObject(payload) ? payload : null;
    throw new Error(body && isJsonString(body.error) ? body.error : `Workflow catalog request failed (${response.status}).`);
  }
  return record(payload);
}

export async function listWorkflowDefinitions(
  apiBase: string,
  companyId: string,
  signal?: AbortSignal,
): Promise<WorkflowDefinitionSummary[]> {
  const payload = await getJson(
    companyOsUrl(apiBase, `/api/company/companies/${companyId}/workflow-definitions`),
    signal,
  );
  return parseWorkflowDefinitionsPayload(payload);
}

export async function getWorkflowDefinition(
  apiBase: string,
  companyId: string,
  definitionId: string,
  signal?: AbortSignal,
): Promise<WorkflowDefinitionDetail> {
  const payload = await getJson(
    companyOsUrl(apiBase, `/api/company/companies/${companyId}/workflow-definitions/${definitionId}`),
    signal,
  );
  return parseWorkflowDefinitionPayload(payload);
}

export async function getWorkflowDefinitionVersion(
  apiBase: string,
  companyId: string,
  definitionId: string,
  version: number,
  signal?: AbortSignal,
): Promise<WorkflowDefinitionVersion> {
  const payload = await getJson(
    companyOsUrl(apiBase, `/api/company/companies/${companyId}/workflow-definitions/${definitionId}/versions/${version}`),
    signal,
  );
  return parseWorkflowDefinitionVersionPayload(payload);
}

export async function diffWorkflowDefinitionVersions(
  apiBase: string,
  companyId: string,
  definitionId: string,
  leftVersion: number,
  rightVersion: number,
  signal?: AbortSignal,
): Promise<WorkflowDefinitionDiff> {
  const payload = await getJson(
    companyOsUrl(
      apiBase,
      `/api/company/companies/${companyId}/workflow-definitions/${definitionId}/versions/${leftVersion}/diff/${rightVersion}`,
    ),
    signal,
  );
  return parseWorkflowDefinitionDiffPayload(payload);
}
