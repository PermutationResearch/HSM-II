import assert from "node:assert/strict";
import { existsSync, mkdtempSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import type { ConnectResult } from "./integration.js";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { ApprovalRequiredError, CompanyOsMcpClient } from "./client.js";
import {
  executeCli,
  followRunEvents,
  helpText,
  main,
  parseCliArgs,
  runTaskAndWatch,
} from "./cli.js";
import { helpFor } from "./cli-parse.js";
import { connectCompanyOsHost } from "./integration.js";

const packageMetadata = JSON.parse(
  readFileSync(new URL("../package.json", import.meta.url), "utf8"),
) as { name: string; version: string };
const packageReference = `${packageMetadata.name}@${packageMetadata.version}`;

function mockFetch(responseBody: unknown) {
  const requests: Array<{ url: string; method: string; body?: unknown }> = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    requests.push({
      url: input.toString(),
      method: init?.method ?? "GET",
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    return new Response(JSON.stringify(responseBody), {
      headers: { "Content-Type": "application/json" },
    });
  };
  return { fetchImpl, requests };
}

test("--help after a command shows help instead of running the command", () => {
  for (const argv of [
    ["login", "--help"],
    ["login", "-h"],
    ["logout", "--help"],
    ["task", "cancel", "task-1", "--confirm", "--help"],
    ["approval", "approve", "approval-1", "--confirm", "-h"],
    ["connect", "claude", "--help=true"],
  ]) {
    const parsed = parseCliArgs(argv);
    assert.equal(parsed.kind, "help", `${argv.join(" ")} must print help, not run`);
    assert.deepEqual(
      (parsed as { topic?: string[] }).topic,
      argv.slice(0, argv[0] === "connect" ? 1 : argv[1]?.startsWith("-") ? 1 : 2),
      `${argv.join(" ")} must print that command's own help`,
    );
  }
  assert.notDeepEqual(
    parseCliArgs(["mcp", "doctor", "--help"]),
    { kind: "help" },
    "mcp keeps its per-command help",
  );
});

test("CLI parser exposes browser login, authentication status, and logout", () => {
  assert.deepEqual(parseCliArgs(["login"]), {
    kind: "login",
    consoleUrl: undefined,
    company: undefined,
    force: false,
    device: false,
    openBrowser: true,
  });
  assert.deepEqual(
    parseCliArgs([
      "login",
      "--console-url",
      "https://console.example",
      "--company",
      "acme",
      "--force",
      "--device",
      "--no-open",
    ]),
    {
      kind: "login",
      consoleUrl: "https://console.example",
      company: "acme",
      force: true,
      device: true,
      openBrowser: false,
    },
  );
  assert.throws(
    () => parseCliArgs(["login", "--scopes", "company_os:tasks"]),
    /unknown option --scopes/,
    "the CLI no longer requests custom scope sets",
  );
  assert.deepEqual(parseCliArgs(["status"]), { kind: "auth_status" });
  assert.deepEqual(parseCliArgs(["logout"]), { kind: "logout" });
  assert.deepEqual(parseCliArgs(["operator-status"]), {
    kind: "utility",
    utility: "status",
    companyId: undefined,
    runId: undefined,
    limit: undefined,
  });
});

test("terminal chat selects the hosted Company OS thread and optional resume id", () => {
  assert.deepEqual(parseCliArgs(["chat"]), { kind: "chat", threadId: undefined });
  assert.deepEqual(parseCliArgs(["chat", "--thread-id", "thread-123"]), {
    kind: "chat",
    threadId: "thread-123",
  });
  assert.throws(() => parseCliArgs(["chat", "--no-start"]), /chat does not accept --no-start/);
});

test("CLI company list reads authority and company use reauthorizes the selected context", async () => {
  assert.deepEqual(parseCliArgs(["company", "list"]), { kind: "company_list" });
  assert.deepEqual(parseCliArgs(["company", "use", "company-2"]), {
    kind: "company_use",
    company: "company-2",
  });

  const { fetchImpl, requests } = mockFetch({ companies: [{ id: "company-1" }] });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", fetchImpl });
  assert.deepEqual(await executeCli(parseCliArgs(["company", "list"]), client), {
    companies: [{ id: "company-1" }],
  });
  assert.equal(requests[0]?.url, "http://company.test/api/company/companies");

  const loginInputs: unknown[] = [];
  const auth = {
    login: async (input?: unknown) => {
      loginInputs.push(input);
      return { authenticated: true, company_id: "company-2", credential_store: "os_keychain" };
    },
    loginDevice: async () => ({}),
    status: async () => ({}),
    logout: async () => ({}),
    access: async () => ({
      accessToken: "unused",
      apiBase: "http://company.test",
      companyId: "company-1",
      principal: "operator",
    }),
  };
  assert.deepEqual(
    await executeCli(parseCliArgs(["company", "use", "company-2"]), undefined, auth),
    {
      authenticated: true,
      company_id: "company-2",
      credential_store: "os_keychain",
    },
  );
  assert.deepEqual(loginInputs, [{ company: "company-2" }]);
});

test("CLI exposes the company document profile and invoice-format override commands", () => {
  assert.deepEqual(parseCliArgs(["company", "profile", "show", "--company-id", "company-1"]), {
    kind: "document_profile_show",
    companyId: "company-1",
    section: "profile",
  });
  assert.deepEqual(
    parseCliArgs(["company", "profile", "set", "--file", "PROFILE.json", "--dry-run"]),
    {
      kind: "document_profile_set",
      companyId: undefined,
      section: "profile",
      file: "PROFILE.json",
      confirm: false,
      dryRun: true,
    },
  );
  assert.deepEqual(parseCliArgs(["company", "invoice-format", "show"]), {
    kind: "document_profile_show",
    companyId: undefined,
    section: "invoice_format",
  });
  assert.deepEqual(
    parseCliArgs([
      "company",
      "invoice-format",
      "set",
      "--file",
      "INVOICE_FORMAT.json",
      "--company-id",
      "company-1",
      "--confirm",
    ]),
    {
      kind: "document_profile_set",
      companyId: "company-1",
      section: "invoice_format",
      file: "INVOICE_FORMAT.json",
      confirm: true,
    },
  );
});

test("CLI reads the resolved document profile and submits full or invoice-only overrides", async () => {
  const profile = {
    schema: "company_os.document_brand_profile.v1",
    profile_id: "gestion-velora",
    status: "active",
    brand: { display_name: "Gestion Velora" },
    invoice_format: { currency: "CAD", taxes: [{ code: "GST", rate_percent: 5 }] },
  };
  const invoiceOnlyPath = join(
    mkdtempSync(join(tmpdir(), "companyos-invoice-format-")),
    "invoice.json",
  );
  writeFileSync(
    invoiceOnlyPath,
    JSON.stringify({
      schema: "company_os.invoice_format.v1",
      currency: "CAD",
      taxes: [
        { code: "GST", rate_percent: 5 },
        { code: "QST", rate_percent: 9.975 },
      ],
    }),
    "utf8",
  );
  const fullProfilePath = join(
    mkdtempSync(join(tmpdir(), "companyos-document-profile-")),
    "profile.json",
  );
  writeFileSync(fullProfilePath, JSON.stringify({ document_profile: profile }), "utf8");

  const requests: Array<{ url: string; method: string; body?: unknown }> = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    requests.push({
      url: input.toString(),
      method: init?.method ?? "GET",
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    const body =
      (init?.method ?? "GET") === "GET"
        ? { schema: "company_os.document_profile_response.v1", document_profile: profile }
        : { schema: "company_os.document_profile_response.v1", document_profile: profile };
    return new Response(JSON.stringify(body), { headers: { "Content-Type": "application/json" } });
  };
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });

  const shown = await executeCli(parseCliArgs(["company", "profile", "show"]), client);
  assert.equal((shown as { schema?: string }).schema, "company_os.document_profile_response.v1");
  await assert.rejects(
    () =>
      executeCli(parseCliArgs(["company", "profile", "set", "--file", fullProfilePath]), client),
    ApprovalRequiredError,
  );
  assert.equal(requests.length, 1, "unconfirmed profile mutation must not call the API");

  await executeCli(
    parseCliArgs(["company", "profile", "set", "--file", fullProfilePath, "--confirm"]),
    client,
  );
  await executeCli(
    parseCliArgs(["company", "invoice-format", "set", "--file", invoiceOnlyPath, "--confirm"]),
    client,
  );

  assert.deepEqual(
    requests.slice(1).map(({ method, url, body }) => ({ method, url, body })),
    [
      {
        method: "PUT",
        url: "http://company.test/api/company/companies/company-1/document-profile",
        body: { document_profile: profile },
      },
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/document-profile",
        body: undefined,
      },
      {
        method: "PUT",
        url: "http://company.test/api/company/companies/company-1/document-profile",
        body: {
          document_profile: {
            ...profile,
            invoice_format: {
              currency: "CAD",
              taxes: [
                { code: "GST", rate_percent: 5 },
                { code: "QST", rate_percent: 9.975 },
              ],
            },
          },
        },
      },
    ],
  );
});

test("CLI document profile dry-run performs read/validation and never sends the PUT", async () => {
  const root = mkdtempSync(join(tmpdir(), "companyos-document-profile-dry-run-"));
  const file = join(root, "profile.json");
  const profile = {
    schema: "company_os.document_brand_profile.v1",
    status: "active",
    brand: { display_name: "Gestion Velora" },
    invoice_format: { currency: "CAD" },
  };
  writeFileSync(file, JSON.stringify(profile), "utf8");
  const { fetchImpl, requests } = mockFetch({ ok: true });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const planned = (await executeCli(
    parseCliArgs(["company", "profile", "set", "--file", file, "--dry-run"]),
    client,
  )) as { dry_run?: boolean; planned_request?: { method?: string; path?: string } };
  assert.equal(planned.dry_run, true);
  assert.equal(planned.planned_request?.method, "PUT");
  assert.equal(planned.planned_request?.path, "/api/company/companies/company-1/document-profile");
  assert.equal(requests.length, 0);
});

test("CLI parser maps operator verbs to bounded canonical commands", () => {
  assert.deepEqual(parseCliArgs(["utilities"]), { kind: "utilities" });
  assert.deepEqual(parseCliArgs(["ps", "--company-id", "company-1", "--limit", "10"]), {
    kind: "ps",
    companyId: "company-1",
    limit: 10,
    taskId: undefined,
    status: undefined,
    offset: undefined,
  });
  assert.deepEqual(parseCliArgs(["diff", "run-1", "frame-a", "frame-b"]), {
    kind: "diff",
    companyId: undefined,
    runId: "run-1",
    fromFrameId: "frame-a",
    toFrameId: "frame-b",
  });
  assert.deepEqual(parseCliArgs(["preview", "run-1", "frame-a", "--operation", "fork"]), {
    kind: "preview",
    companyId: undefined,
    runId: "run-1",
    frameId: "frame-a",
    operation: "fork",
  });
  assert.deepEqual(parseCliArgs(["rewind", "run-1", "frame-a"]), {
    kind: "frame_operation",
    companyId: undefined,
    runId: "run-1",
    frameId: "frame-a",
    operation: "rewind",
  });
  assert.deepEqual(parseCliArgs(["replay", "run-1", "frame-a", "--company-id", "company-1"]), {
    kind: "frame_operation",
    companyId: "company-1",
    runId: "run-1",
    frameId: "frame-a",
    operation: "replay",
  });
  assert.deepEqual(parseCliArgs(["steer", "run-1", "--text", "use the fallback", "--confirm"]), {
    kind: "steer",
    companyId: undefined,
    runId: "run-1",
    text: "use the fallback",
    confirm: true,
  });
});

test("CLI parser exposes the bounded task lifecycle and run-event surface", () => {
  assert.deepEqual(
    parseCliArgs(["task", "list", "--company-id", "company-1", "--state", "open", "--limit", "25"]),
    {
      kind: "task_list",
      companyId: "company-1",
      state: "open",
      agent: undefined,
      limit: 25,
      offset: undefined,
    },
  );
  assert.deepEqual(
    parseCliArgs([
      "task",
      "create",
      "--title",
      "Investigate deployment",
      "--specification",
      "Collect evidence before changing production.",
      "--owner",
      "sre",
      "--priority",
      "3",
      "--confirm",
    ]),
    {
      kind: "task_create",
      companyId: undefined,
      title: "Investigate deployment",
      specification: "Collect evidence before changing production.",
      ownerPersona: "sre",
      priority: 3,
      confirm: true,
    },
  );
  assert.deepEqual(
    parseCliArgs(["task", "events", "task-1", "--after-seq", "8", "--limit", "50"]),
    {
      kind: "task_events",
      companyId: undefined,
      taskId: "task-1",
      afterSeq: 8,
      limit: 50,
    },
  );
  assert.deepEqual(
    parseCliArgs([
      "task",
      "run",
      "task-1",
      "--prompt",
      "Inspect the failed deploy",
      "--skill",
      "diagnosing-bugs",
      "--risk",
      "high",
      "--backend",
      "native",
      "--worker-lane",
      "worker_lite",
      "--idempotency-key",
      "task-1:lifecycle-1",
      "--resume-if-stale",
      "--confirm",
    ]),
    {
      kind: "task_run",
      companyId: undefined,
      taskId: "task-1",
      prompt: "Inspect the failed deploy",
      skillSlug: "diagnosing-bugs",
      riskLevel: "high",
      backend: "native",
      workerLane: "worker_lite",
      idempotencyKey: "task-1:lifecycle-1",
      resumeIfStale: true,
      watch: false,
      confirm: true,
    },
  );
  assert.throws(
    () => parseCliArgs(["task", "run", "task-1", "--confirm"]),
    /--idempotency-key is required/,
  );
  assert.deepEqual(parseCliArgs(["task", "cancel", "task-1", "--reason", "superseded"]), {
    kind: "task_cancel",
    companyId: undefined,
    taskId: "task-1",
    reason: "superseded",
    confirm: false,
  });
  assert.deepEqual(
    parseCliArgs(["events", "run-1", "--after-seq", "13", "--through-seq", "21", "--limit", "100"]),
    {
      kind: "run_events",
      companyId: undefined,
      runId: "run-1",
      afterSeq: 13,
      throughSeq: 21,
      limit: 100,
      follow: false,
      pollMs: undefined,
    },
  );
  assert.throws(
    () => parseCliArgs(["events", "run-1", "--through-seq", "21", "--follow"]),
    /--through-seq cannot be combined with --follow/,
  );
  assert.deepEqual(parseCliArgs(["events", "run-1", "--limit", "0"]), {
    kind: "run_events",
    companyId: undefined,
    runId: "run-1",
    afterSeq: undefined,
    throughSeq: undefined,
    limit: 0,
    follow: false,
    pollMs: undefined,
  });
  assert.throws(
    () => parseCliArgs(["events", "run-1", "--limit", "0", "--follow"]),
    /--limit 0 cannot be combined with --follow/,
  );
});

test("CLI task show reads one canonical company-scoped task", async () => {
  assert.deepEqual(parseCliArgs(["task", "show", "task-1", "--company-id", "company-1"]), {
    kind: "task_show",
    companyId: "company-1",
    taskId: "task-1",
  });
  const { fetchImpl, requests } = mockFetch({ task: { id: "task-1", state: "open" } });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  assert.deepEqual(await executeCli(parseCliArgs(["task", "show", "task-1"]), client), {
    task: { id: "task-1", state: "open" },
  });
  assert.equal(
    requests[0]?.url,
    "http://company.test/api/company/companies/company-1/tasks/task-1",
  );
});

test("CLI task assign uses the governed metadata boundary and requires confirmation", async () => {
  assert.deepEqual(parseCliArgs(["task", "assign", "task-1", "--agent", "reviewer", "--confirm"]), {
    kind: "task_assign",
    companyId: undefined,
    taskId: "task-1",
    agent: "reviewer",
    confirm: true,
  });
  const { fetchImpl, requests } = mockFetch({ task: { id: "task-1", owner_persona: "reviewer" } });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  await assert.rejects(
    () => executeCli(parseCliArgs(["task", "assign", "task-1", "--agent", "reviewer"]), client),
    ApprovalRequiredError,
  );
  assert.equal(requests.length, 0);
  await executeCli(
    parseCliArgs(["task", "assign", "task-1", "--agent", "reviewer", "--confirm"]),
    client,
  );
  assert.deepEqual(requests[0], {
    method: "PATCH",
    url: "http://company.test/api/company/tasks/task-1/context",
    body: { owner_persona: "reviewer", actor: "mcp" },
  });
});

test("CLI task run --watch streams the start receipt and canonical events through terminal state", async () => {
  const command = parseCliArgs([
    "task",
    "run",
    "task-1",
    "--idempotency-key",
    "task-1:watch-1",
    "--watch",
    "--confirm",
  ]);
  assert.equal(command.kind, "task_run");
  if (command.kind !== "task_run") return;
  assert.equal(command.watch, true);

  const responses = [
    { run_id: "run-1", receipt_id: "governance:receipt-1" },
    { events: [{ event_seq: 1, event_type: "started" }], last_seq: 1 },
    { run: { status: "succeeded", terminal: true } },
    { events: [{ event_seq: 2, event_type: "settled" }], last_seq: 2 },
  ];
  const fetchImpl: typeof fetch = async () =>
    new Response(JSON.stringify(responses.shift()), {
      headers: { "Content-Type": "application/json" },
    });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const lines: string[] = [];
  const terminal = await runTaskAndWatch(command, client, {
    stdout: (line) => lines.push(line),
    sleep: async () => {},
    maxPolls: 1,
  });
  assert.deepEqual(terminal, { run_id: "run-1", status: "succeeded", last_seq: 2 });
  assert.deepEqual(
    lines.map((line) => JSON.parse(line)),
    [
      { run_id: "run-1", receipt_id: "governance:receipt-1" },
      { event_seq: 1, event_type: "started" },
      { event_seq: 2, event_type: "settled" },
    ],
  );
});

test("CLI memory search stays a read-only proxy over the canonical memory route", async () => {
  assert.deepEqual(
    parseCliArgs([
      "memory",
      "search",
      "pricing",
      "--scope",
      "company",
      "--latest-only",
      "--artifact-type",
      "decision",
    ]),
    {
      kind: "memory_search",
      companyId: undefined,
      query: "pricing",
      scope: "company",
      latestOnly: true,
      artifactType: "decision",
    },
  );
  assert.deepEqual(parseCliArgs(["memory", "search"]), {
    kind: "memory_search",
    companyId: undefined,
    query: undefined,
    scope: undefined,
    latestOnly: false,
    artifactType: undefined,
  });
  assert.throws(() => parseCliArgs(["memory", "append"]), /memory expects search/);
  const { fetchImpl, requests } = mockFetch({ artifacts: [{ id: "memory-1" }] });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  assert.deepEqual(await executeCli(parseCliArgs(["memory", "search", "pricing"]), client), {
    artifacts: [{ id: "memory-1" }],
  });
  assert.equal(requests[0]?.method, "GET");
  assert.equal(
    requests[0]?.url,
    "http://company.test/api/company/companies/company-1/memory?q=pricing",
  );
});

test("CLI parser exposes authoritative approvals and receipt evidence commands", () => {
  assert.deepEqual(
    parseCliArgs(["approvals", "--status", "pending", "--limit", "25", "--offset", "5"]),
    {
      kind: "approval_list",
      companyId: undefined,
      status: "pending",
      limit: 25,
      offset: 5,
    },
  );
  assert.deepEqual(
    parseCliArgs(["approval", "decide", "approval-1", "--decision", "approved", "--confirm"]),
    {
      kind: "approval_decide",
      companyId: undefined,
      approvalId: "approval-1",
      decision: "approved",
      reason: undefined,
      confirm: true,
    },
  );
  assert.deepEqual(parseCliArgs(["receipt", "list"]), {
    kind: "receipt_list",
    companyId: undefined,
    limit: undefined,
  });
  assert.deepEqual(parseCliArgs(["receipt", "show", "terminal:receipt-1"]), {
    kind: "receipt_show",
    companyId: undefined,
    receiptId: "terminal:receipt-1",
  });
  assert.deepEqual(parseCliArgs(["receipt", "verify", "terminal:receipt-1"]), {
    kind: "receipt_verify",
    companyId: undefined,
    receiptId: "terminal:receipt-1",
  });
  assert.throws(
    () => parseCliArgs(["approval", "decide", "approval-1", "--decision", "maybe"]),
    /--decision must be approved or rejected/,
  );
});

test("CLI approval details and approve/reject aliases preserve the operator reason", async () => {
  assert.deepEqual(parseCliArgs(["approval", "show", "approval-1"]), {
    kind: "approval_show",
    companyId: undefined,
    approvalId: "approval-1",
  });
  assert.deepEqual(
    parseCliArgs([
      "approval",
      "reject",
      "approval-1",
      "--reason",
      "insufficient evidence",
      "--confirm",
    ]),
    {
      kind: "approval_decide",
      companyId: undefined,
      approvalId: "approval-1",
      decision: "rejected",
      reason: "insufficient evidence",
      confirm: true,
    },
  );

  const envelope = {
    presentation_revision: 1,
    digests: {
      subject: "sha256:subject",
      presentation: "sha256:presentation",
      request: "sha256:request",
    },
  };
  const requests: Array<{ url: string; method: string; body?: unknown }> = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    requests.push({
      url: input.toString(),
      method: init?.method ?? "GET",
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    const body =
      (init?.method ?? "GET") === "GET"
        ? {
            approvals: [
              {
                id: "approval-1",
                status: "pending",
                decision_contract: { classification: "verifiable", envelope },
              },
            ],
          }
        : { status: "rejected" };
    return new Response(JSON.stringify(body), { headers: { "Content-Type": "application/json" } });
  };
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalCompanyId: "company-1",
    principalToken: "principal-secret",
    fetchImpl,
  });
  const shown = await executeCli(parseCliArgs(["approval", "show", "approval-1"]), client);
  assert.equal((shown as { id?: string }).id, "approval-1");
  await executeCli(
    parseCliArgs([
      "approval",
      "reject",
      "approval-1",
      "--reason",
      "insufficient evidence",
      "--confirm",
    ]),
    client,
  );
  assert.equal((requests.at(-1)?.body as { reason?: string }).reason, "insufficient evidence");
});

test("CLI verify task and run delegate to authoritative drift checks", async () => {
  assert.deepEqual(parseCliArgs(["verify", "task", "task-1", "--company-id", "company-1"]), {
    kind: "verify_task",
    companyId: "company-1",
    taskId: "task-1",
  });
  assert.deepEqual(parseCliArgs(["verify", "run", "run-1"]), {
    kind: "verify_run",
    companyId: undefined,
    runId: "run-1",
  });
  const { fetchImpl, requests } = mockFetch({ verified: true });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  await executeCli(parseCliArgs(["verify", "task", "task-1"]), client);
  await executeCli(parseCliArgs(["verify", "run", "run-1"]), client);
  assert.deepEqual(
    requests.map(({ method, url }) => ({ method, url })),
    [
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/tasks/task-1/verify",
      },
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/agent-runs/run-1/verify",
      },
    ],
  );
});

test("CLI help advertises the task lifecycle and JSONL follow path", () => {
  const help = helpText();
  for (const command of [
    "task list",
    "task create",
    "task run",
    "task cancel",
    "run events",
    "approval list",
    "approval decide",
    "receipt verify",
  ]) {
    assert.match(help, new RegExp(`^  ${command}\\s`, "m"), `root help lists ${command}`);
  }
  const events = helpFor(["events"]);
  assert.match(events, /^company-os run events — /);
  assert.match(events, /--follow/);
  assert.match(events, /Aliases: company-os events/);
  assert.match(helpFor(["approvals"]), /Aliases: company-os approvals/);
});

test("MCP help indexes the operator command tree without contacting the host", async () => {
  const output: string[] = [];
  const exitCode = await main(["mcp", "--help"], {
    stdout: (text) => output.push(text),
    stderr: () => {},
  });
  const help = output.join("");

  assert.equal(exitCode, 0);
  assert.match(help, /Company OS MCP/);
  assert.match(help, /USAGE\s+companyos mcp \[COMMAND\]/);
  for (const command of ["status", "doctor", "tools", "connect", "connectors", "serve"]) {
    assert.match(help, new RegExp(`companyos mcp ${command}`));
  }
  assert.match(help, /host.*authorit|host.*govern/i);
});

test("MCP parser distinguishes status, tools, connectors, client setup, and stdio serving", () => {
  assert.equal(parseCliArgs(["mcp"]).kind, "mcp");
  assert.equal(parseCliArgs(["mcp", "doctor", "--client", "omp"]).kind, "mcp");
  assert.equal(parseCliArgs(["mcp", "tools", "--search", "task"]).kind, "mcp");
  assert.equal(parseCliArgs(["mcp", "connect", "omp"]).kind, "mcp");
  assert.equal(parseCliArgs(["mcp", "connectors", "list"]).kind, "mcp");
  assert.equal(parseCliArgs(["mcp", "connectors", "show", "github"]).kind, "mcp");
  assert.equal(parseCliArgs(["mcp", "connectors", "enable", "github", "--confirm"]).kind, "mcp");
  assert.equal(parseCliArgs(["mcp", "serve", "--stdio"]).kind, "mcp");
  assert.throws(() => parseCliArgs(["mcp", "connectors", "enable", "github"]), /--confirm/);
  assert.throws(
    () => parseCliArgs(["mcp", "connectors", "reconnect", "github"]),
    /unknown|unsupported|expects/i,
  );
});

test("MCP subcommand help shows its real flags without authentication", async () => {
  for (const path of [
    ["status"],
    ["doctor"],
    ["tools"],
    ["connect"],
    ["connectors", "list"],
    ["connectors", "show"],
    ["connectors", "enable"],
    ["serve"],
  ]) {
    const output: string[] = [];
    const exitCode = await main(["mcp", ...path, "--help"], {
      stdout: (text) => output.push(text),
      stderr: () => {},
    });
    assert.equal(exitCode, 0, `help for ${path.join(" ")} must not require a CLI session`);
    assert.match(output.join(""), /USAGE\s+companyos mcp/);
    assert.match(output.join(""), /FLAGS\s+Option\s+Description/);
  }
});

test("CLI approval decision binds the current authoritative envelope and requires confirmation", async () => {
  const envelope = {
    presentation_revision: 1,
    digests: {
      subject: "sha256:subject",
      presentation: "sha256:presentation",
      request: "sha256:request",
    },
  };
  const requests: Array<{ url: string; method: string; body?: unknown }> = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    requests.push({
      url: input.toString(),
      method: init?.method ?? "GET",
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    const body =
      (init?.method ?? "GET") === "GET"
        ? {
            approvals: [
              { id: "approval-1", decision_contract: { classification: "verifiable", envelope } },
            ],
          }
        : { status: "approved" };
    return new Response(JSON.stringify(body), { headers: { "Content-Type": "application/json" } });
  };
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalCompanyId: "company-1",
    principalToken: "principal-secret",
    fetchImpl,
  });
  await assert.rejects(
    () =>
      executeCli(
        parseCliArgs(["approval", "decide", "approval-1", "--decision", "approved"]),
        client,
      ),
    ApprovalRequiredError,
  );
  assert.equal(requests.length, 0);

  await executeCli(
    parseCliArgs(["approval", "decide", "approval-1", "--decision", "approved", "--confirm"]),
    client,
  );
  assert.equal(requests.length, 2);
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/workflow-approvals?limit=200",
  );
  assert.equal(
    requests[1].url,
    "http://company.test/api/company/companies/company-1/workflow-approvals/approval-1/decision",
  );
  assert.deepEqual(requests[1].body, {
    decision: "approved",
    subject_digest: "sha256:subject",
    presentation_digest: "sha256:presentation",
    request_digest: "sha256:request",
    presentation_revision: 1,
    source_channel: "company_os_api",
    idempotency_key: "company-os-cli:approval-1:approved",
  });
});

test("CLI approval and receipt reads delegate to authoritative server routes unchanged", async () => {
  const { fetchImpl, requests } = mockFetch({ schema: "server-authored" });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });

  await executeCli(
    parseCliArgs(["approvals", "--status", "pending", "--limit", "10", "--offset", "2"]),
    client,
  );
  await executeCli(parseCliArgs(["receipt", "list"]), client);
  await executeCli(parseCliArgs(["receipt", "show", "terminal:receipt-1"]), client);
  await executeCli(parseCliArgs(["receipt", "verify", "terminal:receipt-1"]), client);

  assert.deepEqual(
    requests.map(({ method, url }) => ({ method, url })),
    [
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/workflow-approvals?status=pending&limit=10&offset=2",
      },
      { method: "GET", url: "http://company.test/api/company/companies/company-1/receipts" },
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/receipts/terminal%3Areceipt-1",
      },
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/receipts/terminal%3Areceipt-1/verify",
      },
    ],
  );
});

test("CLI parser validates bounded successor branch input and confirmation is explicit", () => {
  const command = parseCliArgs([
    "prepare-fork",
    "run-1",
    "frame-1",
    "--source-checkpoint-id",
    "checkpoint-1",
    "--branches",
    JSON.stringify([
      { label: "primary", workspace_slug: "workspace-primary", budget_scope: "fork/primary" },
      { label: "alternate", workspace_slug: "workspace-alternate", budget_scope: "fork/alternate" },
    ]),
  ]);
  assert.equal(command.kind, "prepare_fork");
  if (command.kind === "prepare_fork") {
    assert.equal(command.confirm, false);
    assert.equal(command.branches.length, 2);
  }
  assert.throws(
    () => parseCliArgs(["preview", "run-1", "frame-1", "--operation", "execute"]),
    /--operation must be rewind, fork, or replay/,
  );
});

test("CLI executes the canonical run-story route without reshaping its payload", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.run_story.v1",
    terminality: { status: "succeeded" },
    legal_actions: [],
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const value = await executeCli(parseCliArgs(["what", "run-1"]), client);
  assert.deepEqual(value, {
    schema: "hsm.company_os.run_story.v1",
    terminality: { status: "succeeded" },
    legal_actions: [],
  });
  assert.equal(requests[0].method, "GET");
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/agent-runs/run-1/story",
  );
});

test("CLI task and run reads delegate to canonical paginated routes", async () => {
  const { fetchImpl, requests } = mockFetch({ items: [] });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });

  await executeCli(
    parseCliArgs([
      "task",
      "list",
      "--state",
      "open",
      "--agent",
      "sre",
      "--limit",
      "10",
      "--offset",
      "2",
    ]),
    client,
  );
  await executeCli(
    parseCliArgs(["task", "events", "task-1", "--after-seq", "4", "--limit", "20"]),
    client,
  );
  await executeCli(
    parseCliArgs(["events", "run-1", "--after-seq", "7", "--through-seq", "15", "--limit", "30"]),
    client,
  );

  assert.deepEqual(
    requests.map((request) => ({ method: request.method, url: request.url })),
    [
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/tasks?state=open&agent=sre&limit=10&offset=2",
      },
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/tasks/task-1/events?after_seq=4&limit=20",
      },
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/agent-runs/run-1/execution-events?after_seq=7&through_seq=15&limit=30",
      },
    ],
  );
});

test("CLI task mutations are confirmed before canonical create, run, and cancel requests", async () => {
  const { fetchImpl, requests } = mockFetch({ accepted: true });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalCompanyId: "company-1",
    principalToken: "principal-secret",
    actor: "operator",
    fetchImpl,
  });
  const unconfirmed = [
    parseCliArgs(["task", "create", "--title", "Investigate"]),
    parseCliArgs(["task", "run", "task-1", "--idempotency-key", "task-1:unconfirmed-1"]),
    parseCliArgs(["task", "cancel", "task-1", "--reason", "obsolete"]),
  ];
  for (const command of unconfirmed) {
    await assert.rejects(() => executeCli(command, client), ApprovalRequiredError);
  }
  assert.equal(requests.length, 0);

  await executeCli(
    parseCliArgs(["task", "create", "--title", "Investigate", "--priority", "2", "--confirm"]),
    client,
  );
  await executeCli(
    parseCliArgs([
      "task",
      "run",
      "task-1",
      "--prompt",
      "Collect evidence",
      "--skill",
      "diagnosing-bugs",
      "--idempotency-key",
      "task-1:run-1",
      "--confirm",
    ]),
    client,
  );
  await executeCli(
    parseCliArgs(["task", "cancel", "task-1", "--reason", "obsolete", "--confirm"]),
    client,
  );

  assert.deepEqual(
    requests.map((request) => ({ method: request.method, url: request.url, body: request.body })),
    [
      {
        method: "POST",
        url: "http://company.test/api/company/companies/company-1/tasks",
        body: { title: "Investigate", priority: 2, actor: "operator" },
      },
      {
        method: "POST",
        url: "http://company.test/api/company/tasks/task-1/execute-worker",
        body: {
          actor: "operator",
          prompt: "Collect evidence",
          skill_slug: "diagnosing-bugs",
          resume_if_stale: false,
        },
      },
      {
        method: "PATCH",
        url: "http://company.test/api/company/tasks/task-1/state",
        body: { state: "cancelled", actor: "operator", reason: "obsolete" },
      },
    ],
  );
});

test("CLI follow streams canonical events and drains once after terminal status", async () => {
  const responses = [
    { run_id: "run-1", events: [{ event_seq: 1, event_type: "execution_start" }], last_seq: 1 },
    { run: { id: "run-1", status: "running", terminal: false } },
    { run_id: "run-1", events: [{ event_seq: 2, event_type: "execution_complete" }], last_seq: 2 },
    { run: { id: "run-1", status: "success", terminal: true } },
    { run_id: "run-1", events: [], last_seq: null },
  ];
  const requests: string[] = [];
  const fetchImpl: typeof fetch = async (input) => {
    requests.push(input.toString());
    return new Response(JSON.stringify(responses.shift()), {
      headers: { "Content-Type": "application/json" },
    });
  };
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const command = parseCliArgs(["events", "run-1", "--follow", "--poll-ms", "100"]);
  assert.equal(command.kind, "run_events");
  if (command.kind !== "run_events") throw new Error("parser returned an unexpected command");
  const lines: string[] = [];

  const result = await followRunEvents(command, client, {
    stdout: (line) => lines.push(line),
    sleep: async () => {},
    maxPolls: 3,
  });

  assert.deepEqual(lines, [
    '{"event_seq":1,"event_type":"execution_start"}\n',
    '{"event_seq":2,"event_type":"execution_complete"}\n',
  ]);
  assert.deepEqual(result, { run_id: "run-1", status: "success", last_seq: 2 });
  assert.deepEqual(requests, [
    "http://company.test/api/company/companies/company-1/agent-runs/run-1/execution-events?after_seq=0&limit=200",
    "http://company.test/api/company/companies/company-1/agent-runs/run-1/story",
    "http://company.test/api/company/companies/company-1/agent-runs/run-1/execution-events?after_seq=1&limit=200",
    "http://company.test/api/company/companies/company-1/agent-runs/run-1/story",
    "http://company.test/api/company/companies/company-1/agent-runs/run-1/execution-events?after_seq=2&limit=200",
  ]);
});

test("CLI mutation commands reuse the existing strict confirmation gate", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.run_fork_gate_selection.v1",
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const command = parseCliArgs([
    "select-winner",
    "fork-1",
    "branch-1",
    "--rationale",
    "stronger evidence",
  ]);
  await assert.rejects(() => executeCli(command, client), /Approval confirmation required/);
  assert.equal(requests.length, 0);
  assert.equal(command.kind, "select_winner");
  if (command.kind !== "select_winner") throw new Error("parser returned an unexpected command");
  await executeCli({ ...command, confirm: true }, client);
  assert.equal(requests.length, 1);
  assert.equal(requests[0].method, "POST");
  assert.deepEqual(requests[0].body, {
    winner_branch_id: "branch-1",
    rationale: "stronger evidence",
  });
});

test("CLI rewind/replay aliases stay read-only and steer delegates to the governed route", async () => {
  const { fetchImpl, requests } = mockFetch({ schema: "hsm.company_os.operator_alias.v1" });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });

  await executeCli(parseCliArgs(["rewind", "run-1", "frame-a"]), client);
  await executeCli(parseCliArgs(["replay", "run-1", "frame-a"]), client);
  const steer = parseCliArgs(["steer", "run-1", "--text", "use the approved fallback"]);
  await assert.rejects(() => executeCli(steer, client), ApprovalRequiredError);
  if (steer.kind !== "steer") throw new Error("parser returned an unexpected command");
  await executeCli({ ...steer, confirm: true }, client);

  assert.deepEqual(
    requests.map((request) => ({ method: request.method, url: request.url, body: request.body })),
    [
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/frame-a/operations/preview?operation=rewind",
        body: undefined,
      },
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/frame-a/operations/preview?operation=replay",
        body: undefined,
      },
      {
        method: "POST",
        url: "http://company.test/api/company/companies/company-1/runs/run-1/steer",
        body: { text: "use the approved fallback" },
      },
    ],
  );
});

test("connect codex compiles a project-scoped, secret-free integration", async () => {
  const projectDir = mkdtempSync(join(tmpdir(), "companyos-connect-codex-"));
  mkdirSync(join(projectDir, ".codex"));
  writeFileSync(join(projectDir, ".codex", "config.toml"), "[features]\nhooks = true\n", "utf8");

  const authHome = join(projectDir, "company-os-auth");
  const command = parseCliArgs([
    "connect",
    "codex",
    "--project-dir",
    projectDir,
    "--install-dir",
    authHome,
    "--no-start",
  ]);
  const result = await executeCli(command);
  assert.deepEqual(result, {
    host: "codex",
    manifest: join(projectDir, "companyos.integration.json"),
    config: join(projectDir, ".codex", "config.toml"),
    server: {
      command: "npx",
      args: ["--yes", "--package", packageReference, "company-os-mcp-server"],
      env: { HSM_COMPANY_API_BASE: "http://127.0.0.1:3847", HSMII_HOME: authHome },
    },
    next_step: "Reload Codex in this project, then ask it to start the Company Passport.",
  });

  const manifest = readFileSync(join(projectDir, "companyos.integration.json"), "utf8");
  const config = readFileSync(join(projectDir, ".codex", "config.toml"), "utf8");
  assert.match(manifest, /"transport": "stdio"/);
  assert.match(config, /\[features\]\nhooks = true/);
  assert.match(config, /\[mcp_servers\.company-os\]/);
  assert.match(config, /command = "npx"/);
  assert.match(config, new RegExp(packageReference.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  assert.match(config, new RegExp(`HSMII_HOME = "${authHome.replaceAll("\\", "\\\\")}"`));
  assert.doesNotMatch(`${manifest}\n${config}`, /(?:TOKEN|SECRET|PASSWORD)\s*[=:]/i);
});

test("connect claude merges Company OS into the project MCP config", async () => {
  const projectDir = mkdtempSync(join(tmpdir(), "companyos-connect-claude-"));
  writeFileSync(
    join(projectDir, ".mcp.json"),
    `${JSON.stringify({ mcpServers: { existing: { command: "existing-mcp" } }, projectSetting: true }, null, 2)}\n`,
    "utf8",
  );

  const result = await executeCli(
    parseCliArgs(["connect", "claude", "--project-dir", projectDir, "--no-start"]),
  );
  assert.deepEqual(result, {
    host: "claude",
    manifest: join(projectDir, "companyos.integration.json"),
    config: join(projectDir, ".mcp.json"),
    server: {
      type: "stdio",
      command: "npx",
      args: ["--yes", "--package", packageReference, "company-os-mcp-server"],
      env: { HSM_COMPANY_API_BASE: "http://127.0.0.1:3847" },
    },
    next_step: "Reload Claude Code in this project, then ask it to start the Company Passport.",
  });

  const config = JSON.parse(readFileSync(join(projectDir, ".mcp.json"), "utf8"));
  assert.equal(config.projectSetting, true);
  assert.deepEqual(config.mcpServers.existing, { command: "existing-mcp" });
  assert.deepEqual(config.mcpServers["company-os"], {
    type: "stdio",
    command: "npx",
    args: ["--yes", "--package", packageReference, "company-os-mcp-server"],
    env: { HSM_COMPANY_API_BASE: "http://127.0.0.1:3847" },
  });
  assert.doesNotMatch(JSON.stringify(config), /(?:TOKEN|SECRET|PASSWORD)/i);
});

function connectResult(value: unknown): ConnectResult {
  assert.ok(value && typeof value === "object" && "next_step" in value, "connect result");
  return value as ConnectResult;
}

test("connect cursor and gemini write their project files without a type field", async () => {
  const projectDir = mkdtempSync(join(tmpdir(), "companyos-connect-cursor-"));
  const cursor = connectResult(
    await executeCli(
      parseCliArgs(["connect", "cursor", "--project-dir", projectDir, "--no-start"]),
    ),
  );
  assert.equal(cursor.config, join(projectDir, ".cursor", "mcp.json"));
  const cursorConfig = JSON.parse(readFileSync(join(projectDir, ".cursor", "mcp.json"), "utf8"));
  assert.deepEqual(cursorConfig.mcpServers["company-os"], {
    command: "npx",
    args: ["--yes", "--package", packageReference, "company-os-mcp-server"],
    env: { HSM_COMPANY_API_BASE: "http://127.0.0.1:3847" },
  });

  const gemini = connectResult(
    await executeCli(
      parseCliArgs(["connect", "gemini", "--project-dir", projectDir, "--no-start"]),
    ),
  );
  assert.equal(gemini.config, join(projectDir, ".gemini", "settings.json"));
  const geminiConfig = JSON.parse(
    readFileSync(join(projectDir, ".gemini", "settings.json"), "utf8"),
  );
  assert.equal(geminiConfig.mcpServers["company-os"].command, "npx");
  assert.doesNotMatch(
    readFileSync(join(projectDir, ".cursor", "mcp.json"), "utf8"),
    /(?:TOKEN|SECRET|PASSWORD)/i,
  );
});

test("connect generic writes no host file and returns the entry to paste", async () => {
  const projectDir = mkdtempSync(join(tmpdir(), "companyos-connect-generic-"));
  const result = connectResult(
    await executeCli(
      parseCliArgs(["connect", "generic", "--project-dir", projectDir, "--no-start"]),
    ),
  );
  assert.equal(result.config, null);
  assert.deepEqual(result.server, {
    type: "stdio",
    command: "npx",
    args: ["--yes", "--package", packageReference, "company-os-mcp-server"],
    env: { HSM_COMPANY_API_BASE: "http://127.0.0.1:3847" },
  });
  assert.equal(existsSync(join(projectDir, ".mcp.json")), false);
  assert.equal(existsSync(join(projectDir, "companyos.integration.json")), true);
});

test("connect rejects an unknown host by name", () => {
  assert.throws(
    () => parseCliArgs(["connect", "emacs"]),
    /connect host must be one of claude, codex, cursor, windsurf, gemini, generic/,
  );
});

test("connect defaults to companion bootstrap and accepts an explicit config-only mode", () => {
  assert.deepEqual(parseCliArgs(["connect", "codex", "--install-dir", "/tmp/company-os"]), {
    kind: "connect",
    host: "codex",
    projectDir: undefined,
    apiBase: undefined,
    installDir: "/tmp/company-os",
    installer: undefined,
    start: true,
    openBrowser: false,
  });
  const explicitlyOpened = parseCliArgs(["connect", "codex", "--open"]);
  assert.equal(explicitlyOpened.kind === "connect" && explicitlyOpened.openBrowser, true);
  assert.equal(parseCliArgs(["connect", "claude", "--no-start"]).kind, "connect");
  const noStart = parseCliArgs(["connect", "claude", "--no-start"]);
  assert.equal(noStart.kind === "connect" && noStart.start, false);
});
