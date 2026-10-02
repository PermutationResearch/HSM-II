// Seeds the isolated video-demo Company OS (scripts/zeron-demo-stack.sh) with
// "Harlow & Co." so ZERON has real product screens to record for V13.
//
//   set -a; source ~/.hsmii-video-demo/env.sh; set +a
//   node scripts/seed-zeron-demo.mjs            # company, people, agents, tasks, memory, first-run evidence
//
// Talks only to HSM_COMPANY_API_BASE (the demo backend on :3947) and refuses
// any other port, so it can never write into the operator's real company.
// State (company id, owner principal token) is written to $STATE/demo.env for ZERON.
import { writeFile, mkdir } from "node:fs/promises";
import { randomUUID } from "node:crypto";
import path from "node:path";
import os from "node:os";

const BASE = process.env.HSM_COMPANY_API_BASE;
const BEARER = process.env.HSM_COMPANY_API_BEARER_TOKEN;
const STATE = process.env.ZERON_DEMO_STATE ?? path.join(os.homedir(), ".hsmii-video-demo");
if (!BASE || !/^http:\/\/127\.0\.0\.1:3947$/.test(BASE)) throw new Error(`refusing: HSM_COMPANY_API_BASE must be the demo backend http://127.0.0.1:3947, got ${BASE}`);
if (!BEARER) throw new Error("HSM_COMPANY_API_BEARER_TOKEN missing (source the demo env.sh)");

let principal = null;
async function api(method, route, body, { token = principal, allow = [] } = {}) {
  const response = await fetch(`${BASE}${route}`, {
    method,
    headers: { authorization: `Bearer ${BEARER}`, "content-type": "application/json", ...(token ? { "x-hsm-principal-token": token } : {}) },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await response.text();
  let json = null; try { json = JSON.parse(text); } catch { /* keep text */ }
  if (!response.ok && !allow.includes(response.status)) throw new Error(`${method} ${route} -> ${response.status}: ${text.slice(0, 600)}`);
  return json ?? text;
}
const log = (...parts) => console.log("•", ...parts);

// 1. Company. Creation is exempt from the principal check and returns the owner's token once.
const home = path.join(STATE, "home", "harlow");
await mkdir(home, { recursive: true });
const created = await api("POST", "/api/company/companies", { slug: "harlow-co", display_name: "Harlow & Co.", hsmii_home: home });
const company = created.company ?? created;
const companyId = company.id ?? created.id;
principal = created.bootstrap?.governance?.principal_token ?? null;
if (!companyId || !principal) throw new Error(`unexpected company response: ${JSON.stringify(created).slice(0, 800)}`);
log("company", companyId);
const C = `/api/company/companies/${companyId}`;

// 2. People and agents. Humans have no adapter_type; agents do.
const roster = await api("GET", `${C}/agents?limit=50`);
const agents = roster.agents ?? roster.items ?? roster;
const owner = (Array.isArray(agents) ? agents : []).find((agent) => ["owner", "admin"].includes(String(agent.role).toLowerCase()));
log("owner agent", owner?.name, owner?.id);
const people = [
  { name: "lena-k", title: "Finance lead", role: "member", briefing: "Owns payments, month-end close and supplier invoices. Approves payments over $1,000." },
  { name: "omar-d", title: "Operations", role: "member", briefing: "Owns suppliers, deliveries and the warehouse schedule." },
  { name: "ana-p", title: "Customer success", role: "member", briefing: "Owns customer onboarding and renewals." },
];
const agentDefs = [
  { name: "finance-agent", title: "Finance agent", role: "agent", adapter_type: "hsm_native_worker", briefing: "Matches invoices to purchase orders and prepares payments. Cannot send payments." },
  { name: "ops-agent", title: "Operations agent", role: "agent", adapter_type: "hsm_native_worker", briefing: "Chases deliveries and keeps supplier records current." },
  { name: "inbox-agent", title: "Inbox agent", role: "agent", adapter_type: "hsm_native_worker", briefing: "Turns incoming email into owned tasks." },
];
const ids = {};
for (const person of [...people, ...agentDefs]) {
  const made = await api("POST", `${C}/agents`, { ...person, ...(owner?.id ? { reports_to: owner.id } : {}) });
  ids[person.name] = (made.agent ?? made).id;
  log("roster", person.name, ids[person.name]);
}

// 3. Workspace documents (evidence) and tasks.
const files = {
  "finance/invoice-2291.txt": "Northwind Supply — Invoice 2291\nSeptember order, 42 cases\nAmount due: $4,200.00\nDue: October 30\n",
  "finance/PO-2291.txt": "Harlow & Co. — Purchase order PO-2291\nSupplier: Northwind Supply\n42 cases · $4,200.00 approved budget\n",
};
for (const [file, content] of Object.entries(files)) {
  await api("PUT", `${C}/workspace/file`, { path: file, content });
  log("file", file);
}
const due = (days) => new Date(Date.now() + days * 86_400_000).toISOString();
const taskDefs = [
  { key: "northwind", title: "Pay Northwind invoice 2291", owner_persona: "lena-k", due_at: due(3), priority: 1,
    specification: "Northwind Supply emailed invoice 2291 ($4,200) for the September order, due October 30. Match it to PO-2291, then pay once Lena approves.",
    workspace_attachment_paths: ["finance/invoice-2291.txt", "finance/PO-2291.txt"], source: "email", source_ref: "Northwind Supply · Invoice 2291", tags: ["finance", "supplier"] },
  { key: "insurance", title: "Renew warehouse insurance policy", owner_persona: "omar-d", due_at: due(9), priority: 2, specification: "The policy expires on November 12. Compare the renewal quote with last year's cover." },
  { key: "atlas", title: "Reply to Atlas Print about the quote", owner_persona: "ana-p", due_at: due(2), priority: 2, specification: "Atlas Print asked whether the October quote still holds. Confirm the price and delivery date." },
  { key: "riverline", title: "Onboard Riverline as a new customer", owner_persona: "ana-p", due_at: due(6), priority: 2, specification: "Riverline signed on Monday. Set up their account, send the welcome pack and book the kickoff call." },
  { key: "books", title: "Close September books", owner_persona: "lena-k", due_at: due(4), priority: 1, specification: "Reconcile September transactions and prepare the month-end report." },
  { key: "delivery", title: "Chase late delivery from Crane & Sons", owner_persona: "omar-d", due_at: due(1), priority: 1, specification: "The pallet due Friday has not arrived. Get a new delivery date and update the warehouse schedule." },
];
const tasks = {};
for (const { key, ...task } of taskDefs) {
  const made = await api("POST", `${C}/tasks`, task);
  tasks[key] = (made.task ?? made).id;
  log("task", task.title, tasks[key]);
}

// 4. Company memory (reviewed knowledge the finance agent will reuse). ZERON has
// no memory view; a failure here is reported, not fatal. (2026-09-29: the
// handler fails with "permission denied for table company_principal_tokens" on
// the runtime lane, a backend grant bug.)
try {
  await api("POST", `${C}/memory`, { title: "Match Northwind invoices to a PO before approval", body: "Northwind Supply invoices are matched to a purchase order before anyone approves payment. Learned from task 'Pay Northwind invoice 2291'; reviewed by Lena K.", scope: "shared", tags: ["finance", "northwind"] });
  log("memory entry");
} catch (error) { console.warn("! memory entry not written:", error.message); }

// 5. What ZERON's Home needs to leave its guided first run: model evidence under
// 15 minutes old and a finished agent run with execution events
// (src/company_os/setup_readiness.rs). Run this seed right before recording.
await api("POST", `${C}/intelligence/resilience/records`, {
  command: "record_provider_snapshot", snapshotId: randomUUID(), evidenceAsOf: new Date().toISOString(), source: "video-demo-seed",
  observations: [{ providerKey: "openrouter", health: "healthy", quota: null, details: {} }], idempotencyKey: `video-demo-${Date.now()}`,
});
log("model evidence");
const run = await api("POST", `${C}/agent-runs`, { task_id: tasks.northwind, company_agent_id: ids["finance-agent"], external_run_id: `video-demo-${Date.now()}`, external_system: "hsm_native_worker", summary: "Matched invoice 2291 to PO-2291; payment waits for Lena K." });
const runId = (run.run ?? run).id;
for (const [event_type, phase] of [["run_started", "start"], ["tool_call", "evidence"], ["tool_result", "evidence"], ["run_completed", "finish"]]) {
  await api("POST", `${C}/agent-runs/${runId}/execution-events`, { event_type, phase });
}
await api("PATCH", `${C}/agent-runs/${runId}`, { status: "success", expected_status: "running", finished_at: true });
log("finished agent run", runId);

await writeFile(path.join(STATE, "demo.env"), [
  `export HSM_COMPANY_ID='${companyId}'`,
  `export HSM_PRINCIPAL_TOKEN='${principal}'`,
  `export HSM_COMPANY_PRINCIPAL_TOKEN='${principal}'`,
  `export HSM_COMPANY_OS_AUTH_HOME='${path.join(STATE, "auth-empty")}'`,
  `export COMPANY_OS_DESKTOP_AUTOSTART=0`,
].join("\n") + "\n", { mode: 0o600 });
await mkdir(path.join(STATE, "auth-empty"), { recursive: true });
await writeFile(path.join(STATE, "seed.json"), JSON.stringify({ companyId, owner: owner ?? null, ids, tasks, runId }, null, 2), { mode: 0o600 });
log("wrote", path.join(STATE, "demo.env"));
