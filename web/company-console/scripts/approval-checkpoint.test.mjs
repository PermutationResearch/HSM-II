import assert from "node:assert/strict";
import test from "node:test";

import { approvalCheckpointFromMessage } from "../app/lib/approval-checkpoint.ts";

const key = `approval:v1:${"a".repeat(64)}`;

test("a governed pending tool call exposes its exact approval and resume identity", () => {
  const message = `approval pending (approval_request_id=example approval_key=${key}): a separate human must approve this exact call`;
  assert.deepEqual(approvalCheckpointFromMessage(message), {
    approvalKey: key,
    resumeToken: key,
  });
});

test("an executor resume token takes precedence without changing the approval identity", () => {
  const executionId = "00000000-0000-4000-8000-000000000001";
  assert.deepEqual(approvalCheckpointFromMessage(`approval pending (execution_id=${executionId} approval_key=${key})`), {
    approvalKey: key,
    resumeToken: executionId,
  });
});

test("a generic error cannot invent a governed approval key", () => {
  assert.deepEqual(approvalCheckpointFromMessage("approval required for 'bash'"), {
    approvalKey: null,
    resumeToken: null,
  });
});
