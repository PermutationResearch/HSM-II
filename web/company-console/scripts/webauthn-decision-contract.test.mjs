import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const root = new URL("../../../", import.meta.url);

async function source(path) {
  return readFile(new URL(path, root), "utf8");
}

test("task decisions verify a target-bound assertion before the mutation receipt", async () => {
  const rust = await source("src/company_os/http_tasks.rs");
  const start = await source("src/company_os/webauthn_api.rs");
  const verify = rust.indexOf("verify_human_approval_tx(");
  const mutation = rust.indexOf("UPDATE tasks SET", verify);
  const receipt = rust.indexOf('"task_policy_decision"', mutation);

  assert.notEqual(verify, -1);
  assert.match(start, /TaskDecision\s*\{/);
  assert.match(start, /task_decision_signing_payload/);
  assert.match(rust, /webauthn_ceremony_id:\s*Option<Uuid>/);
  assert.ok(mutation > verify, "task state must not change before WebAuthn verification");
  assert.ok(receipt > mutation, "the task receipt must follow the verified mutation");
  assert.match(rust.slice(receipt, receipt + 900), /approval_payload/);
  assert.match(rust.slice(receipt, receipt + 900), /webauthn/);
});

test("email decisions bind the current draft and submit the assertion", async () => {
  const rust = await source("src/company_os/workspace_catalog.rs");
  const start = await source("src/company_os/webauthn_api.rs");
  const verify = rust.indexOf("verify_human_approval_tx(");
  const mutation = rust.indexOf("UPDATE company_email_operator_queue", verify);
  const receipt = rust.indexOf('"email_reply_decided"', mutation);

  assert.match(start, /EmailDecision\s*\{/);
  assert.match(start, /suggested_reply_digest/);
  assert.match(rust, /email_decision_signing_payload/);
  assert.ok(mutation > verify, "email state must not change before WebAuthn verification");
  assert.ok(receipt > mutation, "the email receipt must follow the verified mutation");
  assert.match(rust.slice(receipt, receipt + 900), /approval_payload/);
  assert.match(rust.slice(receipt, receipt + 900), /webauthn/);
});

test("the approvals UI starts a ceremony and sends its evidence to both decision routes", async () => {
  const page = await source("web/company-console/app/workspace/approvals/page.tsx");
  assert.match(page, /decisionAuthenticationStartBody/);
  assert.match(page, /getPasskey/);
  assert.match(page, /kind: "task_decision"/);
  assert.match(page, /kind: "email_decision"/);
  assert.match(page, /\.\.\.assertion/);
});

test("the launcher binds loopback while advertising the WebAuthn localhost origin", async () => {
  const launcher = await source("scripts/company-os-up.sh");

  assert.match(launcher, /dev -H 127\.0\.0\.1 -p/);
  assert.match(launcher, /NEXT_PUBLIC_COMPANY_CONSOLE_ORIGIN="http:\/\/localhost:/);
  assert.match(launcher, /HSM_WEBAUTHN_RP_ID="\$\{HSM_WEBAUTHN_RP_ID:-localhost\}"/);
  assert.match(launcher, /HSM_WEBAUTHN_ORIGIN="\$\{HSM_WEBAUTHN_ORIGIN:-http:\/\/localhost:/);
  assert.match(launcher, /UI \(Next dev\):\s+http:\/\/localhost:/);
});

test("AgentChat completion is a channel-bound human request, never a direct done mutation", async () => {
  const chat = await source("web/company-console/app/lib/agent-chat-server.ts");
  const channel = await source("src/company_os/agent_channel.rs");
  const markDone = chat.indexOf('case "mark_done"');
  const nextCase = chat.indexOf('case "requires_human"', markDone);
  const dispatchBranch = chat.slice(markDone, nextCase);
  const helperStart = chat.indexOf("async function executeMarkDoneAction");
  const helperEnd = chat.indexOf("async function executeRequiresHumanAction", helperStart);
  const branch = chat.slice(helperStart, helperEnd);

  assert.match(dispatchBranch, /executeMarkDoneAction/);
  assert.doesNotMatch(branch, /JSON\.stringify\(\{ state: "done" \}\)/);
  assert.match(branch, /agent-channels/);
  assert.match(branch, /channel-decision-request/);
  const typedRequest = channel.indexOf("request_task_state_decision_tx");
  const nextSend = channel.indexOf("send_message_with_reply_tx", typedRequest);
  const typedBranch = channel.slice(typedRequest, nextSend + 2000);
  assert.match(typedBranch, /task_state_decision/);
  assert.doesNotMatch(typedBranch, /UPDATE\s+tasks/i);

  const tasks = await source("src/company_os/http_tasks.rs");
  const requestStart = tasks.indexOf("async fn post_channel_task_decision_request");
  const requestEnd = tasks.indexOf("async fn post_task_decision", requestStart);
  const requestHandler = tasks.slice(requestStart, requestEnd);
  assert.match(requestHandler, /request_task_state_decision_tx/);
  assert.match(requestHandler, /channel_task_decision_requested/);
  assert.doesNotMatch(requestHandler, /settle_task_terminal_tx/);

  const statePatch = tasks.indexOf("async fn patch_task_state");
  const verification = tasks.indexOf("verify_human_approval_tx(", statePatch);
  const settlement = tasks.indexOf("settle_task_terminal_tx(", statePatch);
  assert.ok(verification > statePatch);
  assert.ok(settlement > verification, "task settlement must follow channel-bound WebAuthn verification");
});
