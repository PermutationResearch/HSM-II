import assert from "node:assert/strict";
import test from "node:test";

import {
  parseWorkflowDefinitionDiffPayload,
  parseWorkflowDefinitionPayload,
  parseWorkflowDefinitionsPayload,
  parseWorkflowDefinitionVersionPayload,
} from "../app/lib/workflow-definitions-model.ts";

const definitionId = "00000000-0000-0000-0000-000000000002";
const versionId = "00000000-0000-0000-0000-000000000003";

test("catalog parser preserves immutable version and promotion evidence", () => {
  const definitions = parseWorkflowDefinitionsPayload({
    schema: "hsm.company_os.workflow_definition_catalog.v1",
    definitions: [{
      id: definitionId,
      slug: "implement-reviewed",
      name: "Implement reviewed",
      description: "Implement, validate, review.",
      latestVersion: 2,
      latestVersionId: versionId,
      definitionHash: `sha256:${"a".repeat(64)}`,
      promotionStatus: "candidate",
    }],
  });
  assert.equal(definitions[0].latestVersionId, versionId);
  assert.equal(definitions[0].promotionStatus, "candidate");
});

test("detail and version parsers keep source, IR, provenance, and promotion history", () => {
  const detail = parseWorkflowDefinitionPayload({
    definition: {
      id: definitionId,
      slug: "implement-reviewed",
      createdAt: "2026-08-08T00:00:00Z",
      createdBy: "operator",
      versions: [{
        id: versionId,
        version: 1,
        sourceHash: `sha256:${"b".repeat(64)}`,
        definitionHash: `sha256:${"a".repeat(64)}`,
        createdAt: "2026-08-08T00:00:00Z",
        createdBy: "operator",
        provenance: { repository: true },
        promotionStatus: "draft",
      }],
    },
  });
  assert.equal(detail.versions[0].id, versionId);
  assert.deepEqual(detail.versions[0].provenance, { repository: true });

  const version = parseWorkflowDefinitionVersionPayload({
    version: {
      id: versionId,
      definitionId,
      version: 1,
      source: "---\nname: Implement reviewed\n---",
      sourceHash: `sha256:${"b".repeat(64)}`,
      definitionHash: `sha256:${"a".repeat(64)}`,
      compiledIr: { schema: "hsm.company_os.workflow_definition.v2", root: { id: "delivery", kind: "sequence" } },
      provenance: { repository: true },
      createdAt: "2026-08-08T00:00:00Z",
      createdBy: "operator",
      promotionEvents: [{
        id: "00000000-0000-0000-0000-000000000004",
        sequence: 1,
        status: "draft",
        evidence: {},
        createdAt: "2026-08-08T00:00:00Z",
        createdBy: "operator",
      }],
    },
  });
  assert.equal(version.compiledIr.root.id, "delivery");
  assert.equal(version.promotionEvents[0].sequence, 1);
  assert.equal(version.promotionEvents.at(-1).status, "draft");
});

test("diff parser preserves deterministic pointer changes and rejects malformed payloads", () => {
  const diff = parseWorkflowDefinitionDiffPayload({
    definitionId,
    leftVersion: 1,
    rightVersion: 2,
    changed: true,
    changes: [{ path: "/root/children/1", left: null, right: { id: "review" } }],
  });
  assert.equal(diff.changes[0].path, "/root/children/1");

  assert.throws(
    () => parseWorkflowDefinitionsPayload({ definitions: [{ id: definitionId }] }),
    /malformed/i,
  );
});
