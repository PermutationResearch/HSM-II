import assert from "node:assert/strict";
import test from "node:test";

import {
  parseWorkflowDefinitionPreviewResponse,
} from "../app/lib/workflow-authoring-preview.ts";

const diagnostic = {
  code: "workflow.attribute.required",
  message: "Task requires an id attribute",
  span: { line: 8, column: 3, endLine: 8, endColumn: 9 },
};

test("parses a valid preview without reordering the authored tree", () => {
  const result = parseWorkflowDefinitionPreviewResponse(200, {
    schema: "hsm.company_os.workflow_definition_preview.v1",
    valid: true,
    definition: { schema: "hsm.company_os.workflow_definition.v2", name: "Reviewed change" },
    canonicalJson: "{\"name\":\"Reviewed change\"}",
    contentHash: `sha256:${"a".repeat(64)}`,
    tree: {
      id: "root",
      kind: "sequence",
      children: [
        { id: "implement", kind: "task", children: [] },
        {
          id: "review-loop",
          kind: "loop",
          children: [
            { id: "validate", kind: "task", children: [] },
            { id: "review", kind: "review", children: [] },
          ],
        },
        { id: "ship-gate", kind: "approval", children: [] },
      ],
    },
    diagnostics: [],
  });

  assert.equal(result.valid, true);
  assert.deepEqual(result.tree.children.map((node) => node.id), [
    "implement",
    "review-loop",
    "ship-gate",
  ]);
  assert.deepEqual(result.tree.children[1].children.map((node) => node.id), [
    "validate",
    "review",
  ]);
});

test("treats a 422 compiler rejection as a typed invalid preview", () => {
  const result = parseWorkflowDefinitionPreviewResponse(422, {
    schema: "hsm.company_os.workflow_definition_preview.v1",
    valid: false,
    error: "Task requires an id attribute",
    diagnostics: [diagnostic],
  });

  assert.equal(result.valid, false);
  assert.equal(result.error, diagnostic.message);
  assert.deepEqual(result.diagnostics, [diagnostic]);
});

test("rejects malformed bodies and unexpected HTTP statuses", () => {
  assert.throws(
    () => parseWorkflowDefinitionPreviewResponse(200, { valid: true }),
    /malformed/i,
  );
  assert.throws(
    () => parseWorkflowDefinitionPreviewResponse(500, { error: "down" }),
    /500/,
  );
});
