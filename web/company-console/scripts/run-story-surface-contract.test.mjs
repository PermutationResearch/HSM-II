import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(ROOT, path), "utf8");

test("run detail has one server-authoritative story source", () => {
  const coordinator = read("app/components/console/VerifiedRunTimeline.tsx");
  const client = read("app/lib/run-story.ts");
  const page = read("app/workspace/runs/[runId]/page.tsx");

  assert.match(coordinator, /fetchRunStory/);
  assert.match(client, /agent-runs\/\$\{encodeURIComponent\(runId\)\}\/story/);
  assert.match(client, /hsm\.company_os\.run_story\.v1/);
  assert.doesNotMatch(coordinator, /buildVerifiedTaskRun|verified_run_status|statusFromRun/);
  assert.doesNotMatch(page, /RunRewindPointsCard|RunBeadCorrelationCard/);
});

test("Console reads and renders the server-authored operator vocabulary without inferring authority", () => {
  const coordinator = read("app/components/console/VerifiedRunTimeline.tsx");
  const client = read("app/lib/run-story.ts");
  const vocabulary = read("app/components/console/RunStoryOperatorVocabulary.tsx");

  assert.match(coordinator, /fetchOperatorVocabulary/);
  assert.match(coordinator, /RunStoryOperatorVocabulary/);
  assert.match(client, /\/api\/company\/operator-vocabulary/);
  assert.match(client, /hsm\.company_os\.operator_vocabulary\.v1/);
  assert.match(client, /OPERATOR_DISPOSITIONS/);
  assert.match(vocabulary, /server-authored contract/);
  assert.match(vocabulary, /contract\.disposition/);
  assert.match(vocabulary, /contract\.authority/);
  assert.match(vocabulary, /contract\.evidence/);
  assert.match(vocabulary, /run-story actions remain governed/);
  assert.doesNotMatch(vocabulary, /fetch\(|method:\s*["']POST["']/);
});

test("server conclusions, degradation, and legal actions are rendered without client inference", () => {
  const coordinator = read("app/components/console/VerifiedRunTimeline.tsx");
  const actions = read("app/components/console/RunStoryActionBar.tsx");

  assert.match(coordinator, /story\.run\.terminal/);
  assert.match(coordinator, /story\.run\.result_withheld/);
  assert.match(coordinator, /story\.projection\.reasons/);
  assert.match(coordinator, /story\.conclusions\.map/);
  assert.match(coordinator, /actions=\{story\.legal_actions\}/);
  assert.match(actions, /actions\.find\(\(action\) => action\.id === "decide_approval"\)/);
  assert.doesNotMatch(actions, /statusFromRun|verified_run_status|mutation_proposals/);
});

test("the server-authored effective run contract explains limits, consumption, and stop reason", () => {
  const client = read("app/lib/run-story.ts");
  const inspector = read("app/components/console/RunStoryInspector.tsx");

  assert.match(client, /effective_run_contract/);
  assert.match(client, /hsm\.company_os\.effective_run_contract\.v1/);
  assert.match(inspector, /story\.effective_run_contract\.terminal\.label/);
  assert.match(inspector, /story\.effective_run_contract\.limits/);
  assert.match(inspector, /story\.effective_run_contract\.consumption/);
  assert.match(inspector, /Effective run contract/);
  assert.doesNotMatch(inspector, /status\s*===|statusFromRun|verified_run_status/);
});

test("the three-pane story stays keyboard-native and bounds raw evidence work", () => {
  const nodes = read("app/components/console/RunStoryNodeTree.tsx");
  const raw = read("app/components/console/RunStoryRawEvidence.tsx");
  const rail = read("app/components/console/RunStoryEvidenceRail.tsx");
  const actionBar = read("app/components/console/RunStoryActionBar.tsx");

  assert.match(nodes, /<ol/);
  assert.match(nodes, /<button/);
  assert.match(nodes, /aria-current=\{selected \? "step"/);
  assert.match(nodes, /node\.node_key/);
  assert.match(nodes, /iteration \{node\.iteration_index\}/);
  assert.doesNotMatch(nodes, /role="tree"/);
  assert.match(raw, /<details/);
  assert.match(raw, /\{open \? \(/, "raw JSON should only render after the drawer opens");
  assert.match(rail, /window\?\.truncated/);
  assert.match(actionBar, /aria-live="polite"/);
  assert.match(actionBar, /motion-reduce:backdrop-blur-none/);
  const inspector = read("app/components/console/RunStoryInspector.tsx");
  assert.match(inspector, /frame\.isolation_key/);
  assert.match(inspector, /RunStoryFrameOperations/);
});

test("decision evidence is a bounded read-only progressive surface", () => {
  const coordinator = read("app/components/console/VerifiedRunTimeline.tsx");
  const client = read("app/lib/run-story.ts");
  const cards = read("app/components/console/RunStoryDecisionCards.tsx");

  assert.match(client, /RunStoryDecisionCard/);
  assert.match(client, /decisions: RunStoryDecisionCard\[\]/);
  assert.match(coordinator, /RunStoryDecisionCards/);
  assert.match(coordinator, /decisions=\{story\.decisions\}/);
  assert.match(cards, /Prediction is currently uncalibrated/);
  assert.match(cards, /<details/);
  assert.match(cards, /decisionCardView/);
  assert.doesNotMatch(cards, /fetch\(|<button|method:\s*["']POST["']/);
});

test("authoritative decision cards use only the narrow read-only grant", () => {
  const migration = read("../../migrations/20260831010000__trace_router_decision_readonly_grant.sql");
  assert.match(migration, /GRANT SELECT ON TABLE public\.trace_router_decisions TO hsm_company_readonly/);
  assert.doesNotMatch(migration, /INSERT|UPDATE|DELETE/);
});
