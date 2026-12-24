import assert from "node:assert/strict";
import test from "node:test";

import { ApprovalRequiredError, CompanyOsMcpApiError, CompanyOsMcpClient } from "./client.js";
import { main, type CliIo } from "./cli.js";
import { approvalPendingOutcome, classifyError, CliUsageError, EXIT_CODES } from "./cli-errors.js";
import { buildToday } from "./cli-today.js";
import { createCompanyOsMcpServer } from "./tool-definitions.js";

type Recorded = { url: string; method: string; body?: unknown; headers: Record<string, string> };

/** A host that answers by path. Unknown paths 404. */
function host(
  routes: Record<
    string,
    unknown | ((url: URL, method: string) => { status: number; body: unknown })
  >,
) {
  const requests: Recorded[] = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    const url = new URL(input.toString());
    const headers: Record<string, string> = {};
    new Headers(init?.headers).forEach((value, key) => {
      headers[key] = value;
    });
    requests.push({
      url: `${url.pathname}${url.search}`,
      method: init?.method ?? "GET",
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
      headers,
    });
    const route = routes[`${init?.method ?? "GET"} ${url.pathname}`] ?? routes[url.pathname];
    const answer =
      typeof route === "function"
        ? (route as (url: URL, method: string) => { status: number; body: unknown })(
            url,
            init?.method ?? "GET",
          )
        : route === undefined
          ? { status: 404, body: { error: "not found" } }
          : { status: 200, body: route };
    return new Response(JSON.stringify(answer.body), {
      status: answer.status,
      headers: { "Content-Type": "application/json" },
    });
  };
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalCompanyId: "company-1",
    principalToken: "principal-secret",
    actor: "operator",
    fetchImpl,
  });
  return { client, requests };
}

const PIPE = { stdoutIsTTY: false, stdinIsTTY: false, stderrIsTTY: false };
const TTY = { stdoutIsTTY: true, stdinIsTTY: true, stderrIsTTY: true };

async function run(argv: string[], io: CliIo = {}) {
  let out = "";
  let err = "";
  const code = await main(argv, {
    env: {},
    terminal: PIPE,
    ask: async () => {
      throw new Error("must not prompt");
    },
    launcher: async () => {
      throw new Error("must not launch");
    },
    ...io,
    stdout: (text) => {
      out += text;
    },
    stderr: (text) => {
      err += text;
    },
  });
  return {
    code,
    out,
    err,
    error: err.trim() ? safeJson(err.trim().split("\n").at(-1) ?? "") : undefined,
  };
}

function safeJson(text: string): Record<string, unknown> | undefined {
  try {
    return JSON.parse(text) as Record<string, unknown>;
  } catch {
    return undefined;
  }
}

test("every failure kind has a distinct, documented exit code", () => {
  const codes = EXIT_CODES.map((entry) => entry.code);
  assert.equal(new Set(codes).size, codes.length);
  assert.ok(!codes.includes(0));
  const kinds = (error: unknown) => classifyError(error, ["task", "create", "--title", "x"]).kind;
  assert.equal(kinds(new CliUsageError("bad")), "usage");
  assert.equal(kinds(new ApprovalRequiredError("creating a task")), "confirmation_required");
  assert.equal(kinds(new CompanyOsMcpApiError(401, "no", {})), "auth_required");
  assert.equal(kinds(new CompanyOsMcpApiError(403, "no", {})), "policy_denied");
  assert.equal(kinds(new CompanyOsMcpApiError(404, "no", {})), "not_found");
  assert.equal(kinds(new CompanyOsMcpApiError(409, "no", {})), "conflict");
  assert.equal(kinds(new CompanyOsMcpApiError(422, "no", {})), "usage");
  assert.equal(kinds(new CompanyOsMcpApiError(429, "no", {})), "unavailable");
  assert.equal(kinds(new CompanyOsMcpApiError(503, "no", {})), "unavailable");
  assert.equal(kinds(new CompanyOsMcpApiError(502, "no", {})), "unavailable");
  assert.equal(kinds(new CompanyOsMcpApiError(504, "no", {})), "unavailable");
  assert.equal(
    kinds(
      new CompanyOsMcpApiError(
        500,
        "operator doctor: permission denied for table company_active_model",
        {},
      ),
    ),
    "error",
    "a host 500 is a defect, not a retryable outage",
  );
  assert.equal(kinds(new TypeError("fetch failed")), "unavailable");
  assert.equal(kinds(Object.assign(new Error("timeout"), { name: "TimeoutError" })), "unavailable");
  assert.equal(kinds(new Error("Not logged in. Run `companyos login` first.")), "auth_required");
  assert.equal(
    kinds(
      new Error(
        "The Company OS session has expired or was revoked. Run `companyos login` to sign in again.",
      ),
    ),
    "auth_required",
  );
  assert.equal(kinds(new Error("boom")), "error");
});

test("error payloads keep the historical error field and add kind, exit code, retryable, and a hint", () => {
  const confirm = classifyError(new ApprovalRequiredError("creating a task"), [
    "task",
    "create",
    "--title",
    "Two words",
    "--dry-run",
  ]);
  assert.equal(confirm.payload.error, "approval_required");
  assert.equal(confirm.exitCode, 4);
  assert.equal(
    confirm.hint,
    "company-os task create --title 'Two words' --confirm",
    "the hint is the same command, confirmed, shell-quoted",
  );
  const api = classifyError(new CompanyOsMcpApiError(503, "down", { error: "down" }));
  assert.equal(api.payload.error, "company_os_api_error");
  assert.equal(api.payload.status, 503);
  assert.equal(api.payload.retryable, true);
  assert.equal(api.payload.hint, "company-os doctor");
  assert.equal(
    classifyError(new CompanyOsMcpApiError(404, "gone", {}), [], { listCommand: "task list" }).hint,
    "company-os task list",
  );
  const refused = classifyError(
    new CompanyOsMcpApiError(409, "pause_pending_worker_yield", {
      error: "pause_pending_worker_yield",
      detail: "Use steer to redirect the run, task cancel to stop it.",
    }),
  );
  assert.equal(refused.exitCode, 7);
  assert.equal(
    refused.hint,
    "Use steer to redirect the run, task cancel to stop it.",
    "the host's own remediation beats a canned hint",
  );
  assert.equal(
    classifyError(new CliUsageError("bad", "task show"), [], { command: "ignored" }).hint,
    "company-os task show --help",
    "a usage error names its own command",
  );
});

test("usage errors exit 2 with one JSON line on stderr and a help hint", async () => {
  const unknown = await run(["frobnicate"]);
  assert.equal(unknown.code, 2);
  assert.equal(unknown.out, "");
  assert.equal(
    unknown.err.trim().split("\n").length,
    1,
    "one line, so the last stderr line is the error",
  );
  assert.equal(unknown.error?.kind, "usage");
  assert.equal(unknown.error?.message, "unknown command frobnicate");
  assert.equal(unknown.error?.hint, "company-os --help");
  const missing = await run(["task", "show"]);
  assert.equal(missing.code, 2);
  assert.equal(missing.error?.hint, "company-os task show --help");
  assert.equal(
    missing.error?.message,
    "task show expects 1 positional argument",
    "the message carries no help dump",
  );
});

test("a human on a terminal gets a readable error, not JSON", async () => {
  const result = await run(["frobnicate"], { terminal: TTY });
  assert.equal(result.code, 2);
  assert.match(
    result.err,
    /^Error \(usage\): unknown command frobnicate\nHint: company-os --help\n$/,
  );
});

test("host refusals map to their exit codes", async () => {
  const { client } = host({
    "/api/company/companies/company-1/tasks/missing": (_url: URL) => ({
      status: 404,
      body: { error: "task not found" },
    }),
    "/api/company/companies/company-1/tasks/locked": (_url: URL) => ({
      status: 403,
      body: { error: "gate refused" },
    }),
    "/api/company/companies/company-1/tasks/busy": (_url: URL) => ({
      status: 503,
      body: { error: "busy" },
    }),
  });
  assert.equal((await run(["task", "show", "missing"], { client })).code, 6);
  assert.equal((await run(["task", "show", "locked"], { client })).code, 8);
  const busy = await run(["task", "show", "busy"], { client });
  assert.equal(busy.code, 9);
  assert.equal(busy.error?.retryable, true);
});

test("an unconfirmed mutation off a terminal exits 4 and sends nothing", async () => {
  const { client, requests } = host({});
  const result = await run(["task", "create", "--title", "Investigate"], { client });
  assert.equal(result.code, 4);
  assert.equal(result.error?.error, "approval_required");
  assert.equal(result.error?.hint, "company-os task create --title Investigate --confirm");
  assert.equal(requests.length, 0);
});

test("on a terminal an unconfirmed mutation previews the request and asks first", async () => {
  const { client, requests } = host({
    "POST /api/company/companies/company-1/tasks": { task: { id: "task-9" } },
  });
  const questions: string[] = [];
  const declined = await run(["task", "create", "--title", "Investigate"], {
    client,
    terminal: TTY,
    ask: async (question) => {
      questions.push(question);
      return false;
    },
  });
  assert.equal(declined.code, 4);
  assert.match(declined.err, /"planned_request"/);
  assert.match(declined.err, /Cancelled; nothing was sent/);
  assert.equal(requests.filter((request) => request.method === "POST").length, 0);

  const accepted = await run(["task", "create", "--title", "Investigate", "--json"], {
    client,
    terminal: TTY,
    ask: async () => true,
  });
  assert.equal(accepted.code, 0);
  assert.deepEqual(JSON.parse(accepted.out), { task: { id: "task-9" } });
  assert.equal(requests.filter((request) => request.method === "POST").length, 1);
  assert.equal(questions.length, 1);

  const scripted = await run(["task", "create", "--title", "Investigate", "--no-input"], {
    client,
    terminal: TTY,
  });
  assert.equal(scripted.code, 4, "--no-input never prompts");
});

test("reads print canonical JSON off a terminal and a table on one", async () => {
  const payload = { tasks: [{ id: "task-1", title: "Ship", state: "open" }], page: {} };
  const { client } = host({ "/api/company/companies/company-1/tasks": payload });
  const piped = await run(["task", "list"], { client });
  assert.equal(piped.code, 0);
  assert.deepEqual(JSON.parse(piped.out), payload);
  const human = await run(["task", "list"], { client, terminal: TTY });
  assert.match(human.out, /^id\s+title\s+state\ntask-1\s+Ship\s+open\n$/);
  const projected = await run(["task", "list", "--fields", "id,state"], { client });
  assert.deepEqual(JSON.parse(projected.out), [{ id: "task-1", state: "open" }]);
  const ids = await run(["tasks", "--quiet"], { client });
  assert.equal(ids.out, "task-1\n");
});

test("--all reads every page of a list command and refuses other commands", async () => {
  const { client, requests } = host({
    "/api/company/companies/company-1/tasks": (url: URL) => {
      const offset = Number(url.searchParams.get("offset") ?? "0");
      return offset === 0
        ? { status: 200, body: { tasks: [{ id: "a" }], page: { next_offset: 1 } } }
        : { status: 200, body: { tasks: [{ id: "b" }], page: {} } };
    },
  });
  const all = await run(["task", "list", "--all", "--quiet"], { client });
  assert.equal(all.code, 0);
  assert.equal(all.out, "a\nb\n");
  assert.equal(requests.length, 2);
  assert.match(requests[0].url, /limit=200/);
  const refused = await run(["task", "show", "a", "--all"], { client });
  assert.equal(refused.code, 2);
});

test("verify drift exits 10; unverifiable receipts are reported, not failed", async () => {
  const { client } = host({
    "/api/company/companies/company-1/tasks/task-1/verify": {
      verified: false,
      has_drift: true,
      drift_kind: "projection",
    },
    "/api/company/companies/company-1/receipts/spend%3Ar-1/verify": {
      verified: false,
      verification_supported: false,
    },
  });
  const drift = await run(["verify", "task", "task-1"], { client });
  assert.equal(drift.code, 10);
  assert.equal(JSON.parse(drift.out).has_drift, true, "the payload still prints");
  const unverifiable = await run(["receipt", "verify", "spend:r-1"], { client });
  assert.equal(unverifiable.code, 0, unverifiable.err);
});

test("a write the host parks for approval exits 5 with a hint", async () => {
  assert.equal(approvalPendingOutcome({ decision: "awaiting_approval" }), true);
  assert.equal(approvalPendingOutcome({ status: "pending_approval" }), true);
  assert.equal(approvalPendingOutcome({ status: "completed" }), false);
  const { client } = host({
    "POST /api/company/companies/company-1/tasks": {
      status: "pending_approval",
      approval_id: "approval-7",
    },
  });
  const parked = await run(["task", "create", "--title", "Pay invoice", "--confirm"], { client });
  assert.equal(parked.code, 5);
  assert.equal(JSON.parse(parked.out).approval_id, "approval-7");
  assert.equal(parked.error?.kind, "approval_pending");
});

test("api is the escape hatch: GET by default, mutations confirmed, dry-run planned, never off /api/", async () => {
  const { client, requests } = host({
    "/api/company/operator-vocabulary": { verbs: [] },
    "POST /api/company/companies/company-1/notes": { id: "note-1" },
  });
  const read = await run(["api", "/api/company/operator-vocabulary", "--query", "x=1"], { client });
  assert.equal(read.code, 0);
  assert.equal(requests.at(-1)?.url, "/api/company/operator-vocabulary?x=1");

  const unconfirmed = await run(
    ["api", "POST", "/api/company/companies/company-1/notes", "-f", "text=hi"],
    { client },
  );
  assert.equal(unconfirmed.code, 4);

  const planned = await run(
    ["api", "POST", "/api/company/companies/company-1/notes", "-f", "text=hi", "--dry-run"],
    { client },
  );
  assert.equal(planned.code, 0);
  assert.deepEqual(JSON.parse(planned.out).planned_request.body, { text: "hi" });

  const before = requests.length;
  const sent = await run(
    [
      "api",
      "POST",
      "/api/company/companies/company-1/notes",
      "--field",
      "text=hi",
      "--idempotency-key",
      "note:1",
      "--confirm",
    ],
    { client },
  );
  assert.equal(sent.code, 0);
  assert.equal(requests.length, before + 1);
  assert.equal(requests.at(-1)?.headers["idempotency-key"], "note:1");

  assert.equal((await run(["api", "/admin"], { client })).code, 2);
  assert.equal((await run(["api", "TRACE", "/api/x"], { client })).code, 2);
  assert.equal(
    (await run(["api", "/api/x", "-f", "a=b"], { client })).code,
    2,
    "GET takes no body",
  );
});

test("today ranks approvals, failures, and waiting tasks, each with its next command", async () => {
  const now = Math.floor(Date.parse("2026-10-15T12:00:00Z") / 1000);
  const report = buildToday(
    {
      approvals: [
        {
          id: "ap-1",
          policy_reason: "Send invoice email",
          risk_level: "medium",
          created_at: "2026-10-15T11:00:00Z",
        },
        { id: "ap-old", expires_at: "2026-10-14T00:00:00Z" },
      ],
      failedRuns: [
        { id: "run-err", summary: "Import failed", finished_at: "2026-10-15T10:00:00Z" },
      ],
      waitingTasks: [{ id: "task-1", title: "Approve budget", display_number: 12 }],
      runningRuns: [{ id: "run-live", started_at: "2026-10-15T11:58:00Z" }],
    },
    now,
    "company-1",
  );
  assert.deepEqual(
    report.needs.map((row) => [row.kind, row.next]),
    [
      ["approve", "company-os approval show ap-1"],
      ["failed", "company-os why run-err"],
      ["task", "company-os task show task-1"],
    ],
    "expired approvals drop out",
  );
  assert.equal(report.needs[0].age, "1h");
  assert.deepEqual(
    report.running.map((row) => row.next),
    ["company-os run events run-live --follow"],
  );

  const { client, requests } = host({
    "/api/company/companies/company-1/workflow-approvals": { approvals: [] },
    "/api/company/companies/company-1/agent-runs": { runs: [] },
    "/api/company/companies/company-1/tasks": { tasks: [] },
  });
  const piped = await run(["today"], { client });
  assert.equal(piped.code, 0, piped.err);
  assert.equal(JSON.parse(piped.out).schema, "company_os.today.v1");
  assert.equal(requests.length, 4, "four sequential reads");
  const human = await run(["today"], { client, terminal: TTY });
  assert.match(human.out, /^Needs you: nothing\.\n\nAgents running: none\.\n$/);
});

test("today shows a repeated failure once, so it does not hide the others", () => {
  const now = Math.floor(Date.parse("2026-10-15T12:00:00Z") / 1000);
  const repeats = Array.from({ length: 30 }, (_, index) => ({
    id: `run-${index}`,
    summary: "Session ended",
    finished_at: `2026-10-15T1${index < 5 ? 1 : 0}:00:00Z`,
  }));
  const report = buildToday(
    {
      approvals: [],
      failedRuns: [
        ...repeats,
        { id: "run-other", summary: "Import failed" },
        { id: "run-a" },
        { id: "run-b", summary: " " },
      ],
      waitingTasks: [],
      runningRuns: [],
    },
    now,
  );
  assert.deepEqual(
    report.needs.map((row) => [row.text, row.next, row.age]),
    [
      ["(30x) Session ended", "company-os why run-0", "1h"],
      ["Import failed", "company-os why run-other", ""],
      ["(2x) Agent run failed, no reason recorded", "company-os why run-a", ""],
    ],
  );
});

test("today --limit sets how many failures are shown", async () => {
  const { client } = host({
    "/api/company/companies/company-1/workflow-approvals": { approvals: [] },
    "/api/company/companies/company-1/agent-runs": {
      runs: Array.from({ length: 9 }, (_, index) => ({
        id: `run-${index}`,
        summary: `Reason ${index}`,
      })),
    },
    "/api/company/companies/company-1/tasks": { tasks: [] },
  });
  const shown = async (...flags: string[]) =>
    JSON.parse((await run(["today", ...flags], { client })).out).needs.length;
  assert.deepEqual(
    [await shown(), await shown("--limit", "2"), await shown("--limit", "50")],
    [5, 2, 9],
  );
});

test("receipt list --limit keeps the newest and says how many it left out", async () => {
  const reply = { schema: "s", receipts: [{ id: "c" }, { id: "b" }, { id: "a" }] };
  const { client } = host({ "/api/company/companies/company-1/receipts": reply });
  const read = async (...flags: string[]) => {
    const parsed = JSON.parse((await run(["receipt", "list", "--json", ...flags], { client })).out);
    return parsed.payload ?? parsed;
  };
  assert.deepEqual(await read(), reply);
  assert.deepEqual(await read("--limit", "3"), reply);
  assert.deepEqual(await read("--limit", "1"), {
    schema: "s",
    receipts: [{ id: "c" }],
    omitted: 2,
  });
});

test("an agent gets the 20 newest receipts unless it asks for more", async () => {
  const receipts = Array.from({ length: 30 }, (_, index) => ({ id: `r-${index}` }));
  const { client } = host({ "/api/company/companies/company-1/receipts": { receipts } });
  const list = createCompanyOsMcpServer({
    client,
    loadAuthFiles: false,
    reloadAuth: async () => {},
  }).toolDefinitions.get("company_os_list_receipts");
  assert.deepEqual(await list?.handler({}), { receipts: receipts.slice(0, 20), omitted: 10 });
  assert.deepEqual(await list?.handler({ limit: 30 }), { receipts });
});

test("today reads far enough back to see past a repeated failure", async () => {
  const { client, requests } = host({
    "/api/company/companies/company-1/workflow-approvals": { approvals: [] },
    "/api/company/companies/company-1/agent-runs": { runs: [] },
    "/api/company/companies/company-1/tasks": { tasks: [] },
  });
  await run(["today"], { client });
  const failed = requests
    .map((request) => new URL(request.url, "http://host"))
    .find((url) => url.searchParams.get("status") === "error");
  assert.equal(failed?.searchParams.get("limit"), "200");
});

test("lifecycle verbs go to the stack launcher with their own flags untouched", async () => {
  const calls: string[][] = [];
  const launcher = async (args: readonly string[]) => {
    calls.push([...args]);
    return 3;
  };
  assert.equal(
    (await run(["up", "--no-open"], { launcher })).code,
    3,
    "the launcher's exit code is the CLI's",
  );
  await run(["stack", "status"], { launcher });
  await run(["run", "dump", "run-1", "--database-url", "postgres://x"], { launcher });
  await run(["doctor", "--execution-path", "codex", "--offline"], { launcher });
  assert.deepEqual(calls, [
    ["up", "--no-open"],
    ["status"],
    ["run", "run-1", "--database-url", "postgres://x"],
    ["doctor", "--execution-path", "codex", "--offline"],
  ]);
});

test("schema, per-command help, --help --json, version, and completion need no host", async () => {
  const schema = await run(["schema"]);
  assert.equal(schema.code, 0);
  assert.equal(JSON.parse(schema.out).schema, "company_os.cli.schema.v1");
  const help = await run(["task", "run", "--help"]);
  assert.match(help.out, /^company-os task run — /);
  assert.match(help.out, /--idempotency-key KEY/);
  const helpJson = await run(["task", "run", "--help", "--json"]);
  assert.deepEqual(
    JSON.parse(helpJson.out).commands.map((command: { id: string }) => command.id),
    ["task.run"],
  );
  assert.match((await run(["--version"])).out, /^\d+\.\d+\.\d+\n$/);
  for (const shell of ["bash", "zsh", "fish"]) {
    const script = await run(["completion", shell]);
    assert.equal(script.code, 0);
    assert.match(script.out, /__complete/);
  }
  const candidates = await run(["__complete", "appr"]);
  assert.equal(candidates.out, "approval\tcommands\n");
  const broken = await run(["__complete", "run", "show", ""], { client: host({}).client });
  assert.equal(broken.code, 0, "completion never fails");
  assert.equal(broken.err, "");
});
