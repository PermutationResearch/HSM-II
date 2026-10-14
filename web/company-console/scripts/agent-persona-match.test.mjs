import assert from "node:assert/strict";
import { test } from "node:test";

import { matchAgentForPersona } from "../app/lib/agent-persona-match.ts";

// Shape of GET /api/company/companies/:id/agents after hire-pack: name is the
// pack template id, title is the roster title, and there is no agent_ref.
const roster = [
  { id: "a-owner", name: "owner", title: null },
  { id: "a-rin", name: "rin", title: "Inbox triage" },
  { id: "a-jordan", name: "jordan", title: "Exception follow-up" },
  { id: "a-alex", name: "alex", title: "Operating review" },
];

test("a hired agent resolves by its roster name, as onboarding sends it", () => {
  assert.equal(matchAgentForPersona(roster, "rin")?.id, "a-rin");
  assert.equal(matchAgentForPersona(roster, "Jordan")?.id, "a-jordan");
});

test("title and legacy agent_ref callers still resolve", () => {
  assert.equal(matchAgentForPersona(roster, "Operating review")?.id, "a-alex");
  assert.equal(matchAgentForPersona([{ id: "x", agent_ref: "cto-agent" }], "cto-agent")?.id, "x");
  assert.equal(matchAgentForPersona(roster, "triage")?.id, "a-rin");
});

test("an exact name beats a title that merely contains the persona", () => {
  const agents = [
    { id: "lead", name: "lead-ops", title: "Alex's backup" },
    { id: "alex", name: "alex", title: "Operating review" },
  ];
  assert.equal(matchAgentForPersona(agents, "alex")?.id, "alex");
});

test("an unknown or empty persona matches nothing", () => {
  assert.equal(matchAgentForPersona(roster, "nova"), undefined);
  assert.equal(matchAgentForPersona(roster, "  "), undefined);
});
