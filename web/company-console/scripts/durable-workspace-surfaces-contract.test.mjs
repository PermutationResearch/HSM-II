import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("routine engine reads, persists, and runs durable routine records", () => {
  const panel = read("app/components/workspace/RoutineEnginePanel.tsx");
  const client = read("app/lib/durable-workspace-client.ts");
  assert.match(panel, /listCompanyRoutines/);
  assert.match(panel, /persistCompanyRoutine/);
  assert.match(panel, /createCompanyRoutineRun/);
  assert.match(panel, /listCompanyRoutineRuns/);
  assert.match(client, /JSON\.stringify\(\{ coalescingKey:/, "routine run payload must follow Rust's camelCase serde contract");
  assert.match(panel, /\[readLoading, setReadLoading\]/, "durable GETs need state distinct from mutations");
  assert.match(panel, /Loading durable routines/, "the pending durable read must be visible in the UI");
  assert.match(panel, /Record run request/, "the API records a run row; it does not execute the routine");
  assert.match(panel, /Save definition/, "routine upsert must be labeled as a definition save");
  assert.doesNotMatch(panel, />Run routine</, "the UI must not claim that inserting a run row executes work");
  assert.doesNotMatch(panel, /crypto\.randomUUID/);
});

test("notification channels use durable trigger-subscription queries", () => {
  const panel = read("app/components/workspace/NotificationConnectorsPanel.tsx");
  assert.match(panel, /useTriggerSubscriptions/);
  assert.match(panel, /useCreateTriggerSubscriptionMutation/);
  assert.match(panel, /buildNotificationSubscriptionPayload/);
  assert.match(panel, /Delivery is not activated/, "unsupported send_notification rows are configuration drafts only");
  assert.doesNotMatch(panel, /channel\.status/, "notification drafts must not echo a legacy active status as deliverable");
  assert.doesNotMatch(panel, /crypto\.randomUUID/);
});

test("protected assignment uses the durable task-delegation ledger", () => {
  const panel = read("app/components/workspace/ProtectedAssignmentPanel.tsx");
  const model = read("app/lib/durable-workspace-surfaces.ts");
  assert.match(panel, /useDelegations/);
  assert.match(panel, /useGovernanceMutations/);
  assert.match(panel, /TASK_MUTATION_SCOPE/);
  assert.match(model, /company_os:tasks/);
  assert.match(panel, /taskAuthorityDecision/);
  assert.match(panel, /broad task mutation authority/, "company_os:tasks is not assignment-only authority");
  assert.doesNotMatch(panel, /down-tree|org-chart subtree/, "the delegation preview does not evaluate assignment topology");
  assert.doesNotMatch(panel, /crypto\.randomUUID/);
});

test("notification draft semantics are enforced by the connector API", () => {
  const connectors = read("../../src/company_os/connectors.rs");
  assert.match(connectors, /notification_draft_requires_configured_connector/);
  assert.match(connectors, /delivery_activated/);
  assert.match(connectors, /"disabled"/);
});
