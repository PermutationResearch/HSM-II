import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";

const baseUrl = process.env.HSM_CONSOLE_URL;
const chromeExecutable = process.env.HSM_CHROME_EXECUTABLE;
const chromeCdpUrl = process.env.HSM_CHROME_CDP_URL;
const requireFromConsole = createRequire(new URL("../package.json", import.meta.url));
const { chromium } = requireFromConsole("playwright");

const companyId = "11111111-1111-4111-8111-111111111111";

/**
 * Presentation proof for the Admission page's parallel-safety evidence
 * (bead hsm-agent-flywheel-operator-rollout-bat): the lease and coordination
 * projections render read-only against a controlled local Company API. Wire
 * authority, tenancy, and receipts are covered by the Rust live-PostgreSQL
 * tests; this pins what the operator actually sees.
 */
test("browser smoke: admission parallel-safety evidence renders lease and coordination projections", {
  skip: !baseUrl || (!chromeExecutable && !chromeCdpUrl),
  timeout: 30_000,
}, async () => {
  const browser = chromeCdpUrl
    ? await chromium.connectOverCDP(chromeCdpUrl, { timeout: 10_000 })
    : await chromium.launch({ headless: true, executablePath: chromeExecutable, timeout: 10_000 });
  const context = await browser.newContext({
    viewport: { width: 390, height: 900 },
    reducedMotion: "reduce",
  });
  const page = await context.newPage();
  const origin = new URL(baseUrl).origin;
  const externalRequests = [];
  const logs = [];
  const mutations = [];

  const json = (route, payload, status = 200) => route.fulfill({
    status,
    contentType: "application/json",
    body: JSON.stringify(payload),
  });

  page.on("console", (message) => {
    if (["error", "warning"].includes(message.type())) logs.push(`${message.type()}: ${message.text()}`);
  });
  page.on("pageerror", (error) => logs.push(`pageerror: ${error.message}`));
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (url.origin !== origin && url.protocol !== "data:") externalRequests.push(request.url());
  });

  const policy = {
    configured: true,
    autonomyEnabled: false,
    killSwitch: false,
    maxConcurrentRuns: 2,
    dailyBudgetCents: 5000,
    activeCompanyRuns: 1,
    dailySpendCents: 100,
    agentRef: "codex",
    agentExists: true,
    agentMonthlyBudgetCents: 20000,
    agentMonthlySpendCents: 400,
    updatedBy: "operator",
    updatedAt: "2026-07-23T00:00:00Z",
  };
  const counts = {
    ready: 1, needs_setup: 0, running: 0, needs_human: 0, blocked: 0, reconcile: 0,
  };

  await page.route("**/api/company/**", async (route) => {
    const request = route.request();
    const { pathname } = new URL(request.url());
    const method = request.method();
    if (method !== "GET") {
      mutations.push(`${method} ${pathname}`);
      return json(route, { error: "read-only proof" }, 405);
    }
    if (pathname === "/api/company/health") {
      return json(route, { postgres_configured: true, postgres_ok: true });
    }
    if (pathname === "/api/company/companies") {
      return json(route, {
        companies: [{
          id: companyId,
          slug: "browser-proof",
          display_name: "Browser proof company",
          created_at: "2026-07-18T00:00:00Z",
        }],
      });
    }
    if (pathname === `/api/company/companies/${companyId}/projects`) return json(route, { projects: [] });
    if (pathname === `/api/company/companies/${companyId}/agents`) return json(route, { agents: [] });
    if (pathname === `/api/company/companies/${companyId}/tasks`) return json(route, { tasks: [] });
    if (pathname === `/api/company/companies/${companyId}/memory/artifacts`) return json(route, { artifacts: [] });
    if (pathname === `/api/company/companies/${companyId}/admission-control`) {
      return json(route, {
        schema: "company_os.admission_control.v1",
        companyId,
        generatedAt: "2026-07-23T00:00:00Z",
        agentRef: "codex",
        authority: "Company OS task admission and receipt ledger",
        policy,
        summary: { total: 1, executableNow: 1, counts },
        decisions: [{
          taskId: "55555555-5555-4555-8555-555555555555",
          beadId: "hsm-proof-1",
          title: "Browser proof task",
          priority: 60,
          taskState: "open",
          agentRef: "codex",
          state: "ready",
          primaryReasonCode: "admission_checks_current",
          nextAction: { kind: "checkout", label: "Start this work" },
          recommendation: null,
          identity: null,
        }],
      });
    }
    if (pathname === `/api/company/companies/${companyId}/admission-control/lease-conflicts`) {
      return json(route, {
        schema: "company_os.admission_lease_conflicts.v1",
        active_exclusive: [{
          path: "src/hot.rs",
          agent_id: "coder-a",
          mode: "exclusive",
          expires_at: "2026-07-23T01:00:00Z",
        }],
        recent_conflicts: [{
          path: "src/hot.rs",
          agent_id: "coder-b",
          detail: { holder: "coder-a" },
          at: "2026-07-23T00:30:00Z",
        }],
        truncated: false,
      });
    }
    if (pathname === `/api/company/companies/${companyId}/admission-control/coordination-evidence`) {
      return json(route, {
        schema: "company_os.admission_coordination.v1",
        window_hours: 24,
        ack_deadline_minutes: 15,
        truncated: false,
        channels: [{
          channel_id: "66666666-6666-4666-8666-666666666666",
          kind: "task_thread",
          name: null,
          bead_id: "hsm-proof-1",
          messages: 5,
          distinct_senders: 2,
          head_sequence: 5,
          last_message_at: "2026-07-23T00:45:00Z",
          acked_messages: 3,
          unacked_overdue: 2,
          delivery_cursors: 1,
          max_delivery_lag: 2,
        }],
      });
    }
    if (pathname === `/api/company/companies/${companyId}/admission-control/selection-decisions`) {
      return json(route, {
        schema: "company_os.admission_selection.v1",
        window_hours: 24,
        truncated: false,
        decisions: [{
          decision_id: "77777777-7777-4777-8777-777777777777",
          task_id: "55555555-5555-4555-8555-555555555555",
          agent_ref: "codex",
          selector_version: "selector-v1",
          score: 87,
          score_components: { skill: 50, recency: 37 },
          required_skills: ["rust"],
          matched_skills: ["rust"],
          capability_fit: "exact",
          recommendation: { admit: true },
          receipt_id: "88888888-8888-4888-8888-888888888888",
          at: "2026-07-23T00:40:00Z",
        }],
      });
    }
    if (pathname === `/api/company/companies/${companyId}/admission-control/claims`) {
      return json(route, {
        schema: "company_os.admission_claims.v1",
        window_hours: 24,
        truncated: false,
        claims: [{
          decision_id: "77777777-7777-4777-8777-777777777777",
          operation_id: "99999999-9999-4999-8999-999999999999",
          task_id: "55555555-5555-4555-8555-555555555555",
          score: 91,
          capability_fit: "exact",
          operation: "claim",
          operation_status: "applied",
          claimed_at: "2026-07-23T00:42:00Z",
        }],
      });
    }
    if (pathname === `/api/company/companies/${companyId}/admission-control/memory-evidence`) {
      return json(route, {
        schema: "company_os.admission_memory_evidence.v1",
        window_hours: 24,
        truncated: false,
        // One live and one expired snapshot: the freshness distinction is the
        // whole point of this card, so the proof must exercise both badges.
        evidence: [{
          evidence_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1",
          bead_id: "hsm-proof-fresh",
          task_id: "55555555-5555-4555-8555-555555555555",
          snapshot_digest: "a".repeat(64),
          source_revision: "rev-fresh-1",
          gate_summary: { passed: 3 },
          capacity_summary: { slots: 2 },
          receipt_id: "88888888-8888-4888-8888-888888888888",
          captured_at: "2026-07-23T00:30:00Z",
          expires_at: "2026-07-23T12:30:00Z",
          stale: false,
        }, {
          evidence_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2",
          bead_id: "hsm-proof-stale",
          task_id: "55555555-5555-4555-8555-555555555555",
          snapshot_digest: "b".repeat(64),
          source_revision: "rev-stale-1",
          gate_summary: { passed: 1 },
          capacity_summary: { slots: 0 },
          receipt_id: "88888888-8888-4888-8888-888888888888",
          captured_at: "2026-07-22T00:30:00Z",
          expires_at: "2026-07-22T12:30:00Z",
          stale: true,
        }],
      });
    }
    return json(route, { error: `unexpected local proof request: ${method} ${pathname}` }, 404);
  });

  try {
    await page.goto(`${baseUrl.replace(/\/$/, "")}/workspace/mission-control`, {
      waitUntil: "domcontentloaded",
      timeout: 15_000,
    });
    await page.getByTestId("admission-parallel-safety").waitFor();

    const lease = page.getByTestId("admission-lease-evidence");
    await lease.getByText("src/hot.rs").first().waitFor();
    await lease.getByText(/held by coder-a until/).waitFor();
    await lease.getByText(/refused for coder-b at/).waitFor();

    const coordination = page.getByTestId("admission-coordination-evidence");
    await coordination.getByText("hsm-proof-1").waitFor();
    await coordination.getByText("2 overdue").waitFor();
    await coordination.getByText(/worst delivery lag 2/).waitFor();
    await coordination.getByText(/last 24 hours/).waitFor();
    await coordination.getByText(/15 minutes/).waitFor();

    // Selector decision evidence (slice 8): score explanations, the
    // candidate -> claim -> outcome bridge, and memory freshness.
    const selection = page.getByTestId("admission-selection-evidence");
    await selection.getByText("score 87").waitFor();
    await selection.getByText(/fit exact · selector-v1/).waitFor();
    await selection.getByText(/agent codex/).waitFor();

    const claims = page.getByTestId("admission-claims-evidence");
    await claims.getByText("claim", { exact: true }).waitFor();
    await claims.getByText("applied").waitFor();
    await claims.getByText("score 91").waitFor();

    const memory = page.getByTestId("admission-memory-evidence");
    await memory.getByText("hsm-proof-fresh").waitFor();
    await memory.getByText("hsm-proof-stale").waitFor();
    // Exact: the badge words are substrings of the bead ids and the card
    // description, so a loose matcher would pass without a badge rendering.
    await memory.getByText("fresh", { exact: true }).waitFor();
    await memory.getByText("stale", { exact: true }).waitFor();
    await memory.getByText(/rev rev-fresh-1/).waitFor();

    // Advisory framing is part of the surface contract.
    await page.getByText("Chat and presence never grant authority; these views change nothing.").waitFor();
    await page.getByText(/Advisory only; chat and presence never grant authority/).waitFor();

    // The evidence surface is read-only: rendering it must not issue any
    // mutation, and the page must be quiet and non-overflowing on mobile.
    assert.deepEqual(mutations, []);
    assert.deepEqual(externalRequests, []);
    assert.deepEqual(logs, []);
    assert.equal(
      await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth),
      0,
      "the mobile admission surface must not overflow horizontally",
    );
  } finally {
    await browser.close();
  }
});

/** The evidence surfaces the Admission page reads, in request order. */
const EVIDENCE_SURFACES = [
  "lease-conflicts",
  "coordination-evidence",
  "selection-decisions",
  "claims",
  "memory-evidence",
];

/**
 * Live-data counterpart to the fixture proof above. The stubbed test pins what
 * the operator sees; this one proves the surfaces are actually WIRED to a real
 * Company OS backend -- that every evidence endpoint answers 200 rather than
 * 404 against the running binary, and that the cards render whatever the ledger
 * really holds (an empty window renders its empty state, which is itself the
 * contract). Opt-in: needs a backend whose migrations include the evidence
 * tables, so it skips unless HSM_ADMISSION_LIVE is set.
 */
test("browser smoke (live data): admission evidence surfaces are wired to the real Company API", {
  skip: !baseUrl || (!chromeExecutable && !chromeCdpUrl) || !process.env.HSM_ADMISSION_LIVE,
  timeout: 60_000,
}, async () => {
  const browser = chromeCdpUrl
    ? await chromium.connectOverCDP(chromeCdpUrl, { timeout: 10_000 })
    : await chromium.launch({ headless: true, executablePath: chromeExecutable, timeout: 10_000 });
  const context = await browser.newContext({ viewport: { width: 390, height: 900 }, reducedMotion: "reduce" });
  const page = await context.newPage();
  const logs = [];
  const mutations = [];
  const evidenceResponses = new Map();

  page.on("console", (message) => {
    if (!["error", "warning"].includes(message.type())) return;
    // The dev server serves no favicon; Chrome requests one unprompted. That
    // 404 is the harness, not the surface under test. Scoped to this exact
    // resource so a real failed request still fails the proof.
    if (message.location()?.url?.endsWith("/favicon.ico")) return;
    logs.push(`${message.type()}: ${message.text()}`);
  });
  page.on("pageerror", (error) => logs.push(`pageerror: ${error.message}`));
  page.on("request", (request) => {
    const { pathname } = new URL(request.url());
    if (request.method() !== "GET" && pathname.startsWith("/api/company/")) {
      mutations.push(`${request.method()} ${pathname}`);
    }
  });
  const failedResponses = [];
  page.on("response", (response) => {
    const { pathname } = new URL(response.url());
    const match = /\/admission-control\/([a-z-]+)$/.exec(pathname);
    if (match) evidenceResponses.set(match[1], response.status());
    // A bare "404" in the console log diagnoses nothing; keep the path.
    if (response.status() >= 400) failedResponses.push(`${response.status()} ${response.request().method()} ${pathname}`);
  });

  try {
    await page.goto(`${baseUrl.replace(/\/$/, "")}/workspace/mission-control`, {
      waitUntil: "domcontentloaded",
      timeout: 30_000,
    });

    // Every card must mount against real data, empty window or not.
    for (const testId of [
      "admission-parallel-safety",
      "admission-lease-evidence",
      "admission-coordination-evidence",
      "admission-selection-evidence",
      "admission-claims-evidence",
      "admission-memory-evidence",
    ]) {
      await page.getByTestId(testId).waitFor({ timeout: 20_000 });
    }

    // Wait for every evidence query to actually come back.
    const deadline = Date.now() + 20_000;
    while (Date.now() < deadline && EVIDENCE_SURFACES.some((s) => !evidenceResponses.has(s))) {
      await page.waitForTimeout(250);
    }

    // The point of the proof: real endpoints, real statuses. A 404 here means
    // the running binary predates the migration that backs the surface.
    for (const surface of EVIDENCE_SURFACES) {
      assert.equal(
        evidenceResponses.get(surface),
        200,
        `${surface} must answer 200 from the live backend (got ${evidenceResponses.get(surface) ?? "no response"})`,
      );
    }

    // Reading evidence never mutates, and the live page must be quiet.
    assert.deepEqual(mutations, [], "rendering evidence must issue no mutation");
    assert.deepEqual(failedResponses, [], "no request may fail against the live backend");
    assert.deepEqual(logs, []);
    assert.equal(
      await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth),
      0,
      "the mobile admission surface must not overflow horizontally",
    );
  } finally {
    await browser.close();
  }
});
