import assert from "node:assert/strict";
import test from "node:test";
import {
  authenticationStartBody,
  creationOptions,
  decisionAuthenticationStartBody,
  registrationFinishBody,
  requestOptions,
  serializePublicKeyCredential,
} from "../app/lib/webauthn-client.ts";

const challenge = "AQIDBA";
const credentialId = "BQYHCA";

test("creation options decode challenge, user id, and excluded credentials", () => {
  const result = creationOptions({
    challenge,
    user: { id: credentialId, name: "owner", displayName: "Owner" },
    excludeCredentials: [{ type: "public-key", id: credentialId }],
  });
  assert.ok(result.publicKey.challenge instanceof ArrayBuffer);
  assert.deepEqual(Array.from(new Uint8Array(result.publicKey.challenge)), [1, 2, 3, 4]);
  assert.deepEqual(Array.from(new Uint8Array(result.publicKey.user.id)), [5, 6, 7, 8]);
  assert.deepEqual(
    Array.from(new Uint8Array(result.publicKey.excludeCredentials[0].id)),
    [5, 6, 7, 8],
  );
});

test("request options decode the challenge and allowed credential ids", () => {
  const result = requestOptions({
    challenge,
    rpId: "example.com",
    allowCredentials: [{ type: "public-key", id: credentialId }],
    userVerification: "required",
  });
  assert.deepEqual(Array.from(new Uint8Array(result.publicKey.challenge)), [1, 2, 3, 4]);
  assert.deepEqual(Array.from(new Uint8Array(result.publicKey.allowCredentials[0].id)), [5, 6, 7, 8]);
});

test("assertion serialization preserves the Rust crate's browser field names", () => {
  const credential = {
    id: "BQYHCA",
    rawId: Uint8Array.from([5, 6, 7, 8]).buffer,
    type: "public-key",
    response: {
      clientDataJSON: Uint8Array.from([1, 2]).buffer,
      authenticatorData: Uint8Array.from([3, 4]).buffer,
      signature: Uint8Array.from([5, 6]).buffer,
      userHandle: null,
    },
    getClientExtensionResults: () => ({}),
  };
  assert.deepEqual(serializePublicKeyCredential(credential), {
    id: "BQYHCA",
    rawId: "BQYHCA",
    type: "public-key",
    extensions: {},
    response: {
      clientDataJSON: "AQI",
      authenticatorData: "AwQ",
      signature: "BQY",
      userHandle: null,
    },
  });
});

test("request builders use the Rust WebAuthn DTO camelCase contract", () => {
  const response = { id: "credential", response: {} };
  assert.deepEqual(registrationFinishBody("ceremony", response), {
    ceremonyId: "ceremony",
    response,
  });
  assert.deepEqual(authenticationStartBody({
    actionKind: "tool_execution",
    osDecision: "pause",
    humanOverride: "confirmed",
    context: { surface: "approvals" },
  }), {
    actionKind: "tool_execution",
    osDecision: "pause",
    humanOverride: "confirmed",
    context: { surface: "approvals" },
  });
  assert.deepEqual(decisionAuthenticationStartBody({
    kind: "task_decision",
    taskId: "task-id",
    decisionMode: "auto",
    reason: "approved_in_ui",
  }), {
    target: {
      kind: "task_decision",
      taskId: "task-id",
      decisionMode: "auto",
      reason: "approved_in_ui",
    },
  });
  assert.deepEqual(decisionAuthenticationStartBody({
    kind: "task_state_decision",
    taskId: "task-id",
    state: "done",
    sourceChannelId: "channel-id",
    sourceMessageId: "message-id",
  }), {
    target: {
      kind: "task_state_decision",
      taskId: "task-id",
      state: "done",
      sourceChannelId: "channel-id",
      sourceMessageId: "message-id",
    },
  });
  assert.deepEqual(decisionAuthenticationStartBody({
    kind: "email_decision",
    itemId: "email-id",
    decision: "reject",
    reason: "rejected_in_ui",
  }), {
    target: {
      kind: "email_decision",
      itemId: "email-id",
      decision: "reject",
      reason: "rejected_in_ui",
    },
  });
});
