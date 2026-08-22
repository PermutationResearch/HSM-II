export const WORKFLOW_DEFINITION_PREVIEW_SCHEMA =
  "hsm.company_os.workflow_definition_preview.v1" as const;

import {
  isNumberValue,
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "./json-value";

export type WorkflowPreviewDiagnostic = {
  code: string;
  message: string;
  span: {
    line: number;
    column: number;
    endLine: number;
    endColumn: number;
  };
};

export type WorkflowPreviewTreeNode = {
  id: string;
  kind: "sequence" | "task" | "parallel" | "loop" | "approval" | "review" | "wait";
  label?: string;
  children: WorkflowPreviewTreeNode[];
};

export type ValidWorkflowDefinitionPreview = {
  schema: typeof WORKFLOW_DEFINITION_PREVIEW_SCHEMA;
  valid: true;
  definition: JsonObject;
  canonicalJson: string;
  contentHash: string;
  tree: WorkflowPreviewTreeNode;
  diagnostics: WorkflowPreviewDiagnostic[];
};

export type InvalidWorkflowDefinitionPreview = {
  schema: typeof WORKFLOW_DEFINITION_PREVIEW_SCHEMA;
  valid: false;
  error: string;
  diagnostics: WorkflowPreviewDiagnostic[];
};

export type WorkflowDefinitionPreview =
  | ValidWorkflowDefinitionPreview
  | InvalidWorkflowDefinitionPreview;

const NODE_KINDS: ReadonlySet<string> = new Set([
  "sequence",
  "task",
  "parallel",
  "loop",
  "approval",
  "review",
  "wait",
]);

function isRecord(value: JsonValue): value is JsonObject {
  return isRecordValue(value);
}

function isPositiveInteger(value: JsonValue): value is number {
  return isNumberValue(value) && Number.isInteger(value) && value > 0;
}

function isNodeKind(value: JsonValue): value is WorkflowPreviewTreeNode["kind"] {
  return isStringValue(value) && NODE_KINDS.has(value);
}

function parseDiagnostic(value: JsonValue): WorkflowPreviewDiagnostic | null {
  if (!isRecord(value) || !isStringValue(value.code) || !isStringValue(value.message)) {
    return null;
  }
  const span = value.span;
  if (
    !isRecord(span) ||
    !isPositiveInteger(span.line) ||
    !isPositiveInteger(span.column) ||
    !isPositiveInteger(span.endLine) ||
    !isPositiveInteger(span.endColumn)
  ) {
    return null;
  }
  return {
    code: value.code,
    message: value.message,
    span: {
      line: span.line,
      column: span.column,
      endLine: span.endLine,
      endColumn: span.endColumn,
    },
  };
}

function parseDiagnostics(value: JsonValue): WorkflowPreviewDiagnostic[] | null {
  if (!Array.isArray(value)) return null;
  const diagnostics = value.map(parseDiagnostic);
  return diagnostics.every((entry): entry is WorkflowPreviewDiagnostic => entry !== null)
    ? diagnostics
    : null;
}

function parseTree(value: JsonValue): WorkflowPreviewTreeNode | null {
  if (
    !isRecord(value) ||
    !isStringValue(value.id) ||
    !isNodeKind(value.kind) ||
    (value.label !== undefined && !isStringValue(value.label)) ||
    !Array.isArray(value.children)
  ) {
    return null;
  }
  const children = value.children.map(parseTree);
  if (!children.every((entry): entry is WorkflowPreviewTreeNode => entry !== null)) return null;
  const node: WorkflowPreviewTreeNode = {
    id: value.id,
    kind: value.kind,
    children,
  };
  if (isStringValue(value.label)) node.label = value.label;
  return node;
}

export function parseWorkflowDefinitionPreviewResponse(
  status: number,
  payload: JsonValue,
): WorkflowDefinitionPreview {
  if (status !== 200 && status !== 422) {
    throw new Error(`Workflow preview request failed with status ${status}.`);
  }
  if (!isRecord(payload) || payload.schema !== WORKFLOW_DEFINITION_PREVIEW_SCHEMA) {
    throw new Error("Workflow preview response is malformed.");
  }
  const diagnostics = parseDiagnostics(payload.diagnostics);
  if (diagnostics === null) throw new Error("Workflow preview response is malformed.");

  if (status === 200 && payload.valid === true) {
    const tree = parseTree(payload.tree);
    if (
      !isRecord(payload.definition) ||
      !isStringValue(payload.canonicalJson) ||
      !isStringValue(payload.contentHash) ||
      tree === null
    ) {
      throw new Error("Workflow preview response is malformed.");
    }
    return {
      schema: WORKFLOW_DEFINITION_PREVIEW_SCHEMA,
      valid: true,
      definition: payload.definition,
      canonicalJson: payload.canonicalJson,
      contentHash: payload.contentHash,
      tree,
      diagnostics,
    };
  }

  if (status === 422 && payload.valid === false && isStringValue(payload.error)) {
    return {
      schema: WORKFLOW_DEFINITION_PREVIEW_SCHEMA,
      valid: false,
      error: payload.error,
      diagnostics,
    };
  }

  throw new Error("Workflow preview response is malformed.");
}

export async function previewWorkflowDefinition(
  apiBase: string,
  companyId: string,
  source: string,
  signal?: AbortSignal,
): Promise<WorkflowDefinitionPreview> {
  const { companyOsUrl } = await import("./company-api-url");
  const response = await fetch(
    companyOsUrl(apiBase, `/api/company/companies/${companyId}/workflows/preview`),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ source }),
      signal,
    },
  );
  let payload: JsonValue;
  try {
    payload = await response.json();
  } catch {
    throw new Error(`Workflow preview returned a non-JSON response (${response.status}).`);
  }
  return parseWorkflowDefinitionPreviewResponse(response.status, payload);
}
