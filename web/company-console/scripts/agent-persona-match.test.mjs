import test from "node:test";
import assert from "node:assert/strict";
import { matchAgentForPersona } from "../app/lib/agent-persona-match.ts";

const roster = [
  { name: "ops-lead", title: "Operations Lead", agent_ref: "ref-ops" },
  { name: "sales-rep", title: "Sales Representative for Operations", agent_ref: "ref-sales" },
  { title: "Legacy Bookkeeper", agent_ref: "legacy-books", adapter_config: { paperclip: { agent_dir: "agents/bookkeeper" } } },
];

test("a persona sent as the roster name resolves to that agent", () => {
  // Onboarding sends the hire-pack template id; a title-substring match would pick another agent.
  assert.equal(matchAgentForPersona(roster, "Sales-Rep")?.agent_ref, "ref-sales", "name match is case-insensitive and wins");
  assert.equal(matchAgentForPersona(roster, "ops-lead")?.agent_ref, "ref-ops");
});

test("older callers still resolve by agent ref, title, or agent directory", () => {
  assert.equal(matchAgentForPersona(roster, "legacy-books")?.title, "Legacy Bookkeeper");
  assert.equal(matchAgentForPersona(roster, "legacy bookkeeper")?.agent_ref, "legacy-books");
  assert.equal(matchAgentForPersona(roster, "bookkeeper")?.agent_ref, "legacy-books", "agent_dir substring");
  assert.equal(matchAgentForPersona(roster, "operations")?.agent_ref, "ref-ops", "title substring is the last resort");
});

test("an empty persona matches nobody", () => {
  assert.equal(matchAgentForPersona(roster, "  "), undefined);
});
