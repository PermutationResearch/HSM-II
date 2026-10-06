import assert from "node:assert/strict";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { test } from "node:test";
import { tmpdir } from "node:os";
import path from "node:path";
import { CompanyOsReadBridge, READ_QUERIES } from "./bridge.js";

const COMPANY = "11111111-1111-1111-1111-111111111111";

function recordingFetch(body: unknown = { tasks: [] }) {
  const calls: { url: string; headers: Record<string, string> }[] = [];
  const impl = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = input instanceof URL ? input.toString() : String(input);
    const headers: Record<string, string> = {};
    new Headers(init?.headers).forEach((value, key) => {
      headers[key] = value;
    });
    calls.push({ url, headers });
    return new Response(JSON.stringify(body), { status: 200 });
  }) as unknown as typeof fetch;
  return { calls, impl };
}

function bridge(overrides: Record<string, unknown> = {}, fetchImpl?: typeof fetch) {
  return new CompanyOsReadBridge(
    {
      apiBase: "http://127.0.0.1:3847",
      bearerToken: "bearer-token",
      defaultCompanyId: COMPANY,
      ...overrides,
    },
    fetchImpl,
  );
}

test("rejects any query that is not on the allowlist", async () => {
  const response = await bridge().handle({ callId: "c1", query: "tasks_delete" });
  assert.equal(response.ok, false);
  assert.match((response as { error: string }).error, /unknown query/);
});

test("does not expose a prototype-chain property as a query", async () => {
  const response = await bridge().handle({ callId: "c1", query: "constructor" });
  assert.equal(response.ok, false);
  assert.match((response as { error: string }).error, /unknown query/);
});

test("every allowlisted query is a GET under /api/company/", () => {
  for (const [name, spec] of Object.entries(READ_QUERIES)) {
    assert.ok(spec.path.startsWith("/api/company/"), `${name} escapes the company API surface`);
  }
});

test("refuses path parameters that could traverse or inject", async () => {
  const rejected = ["../../admin", "a/b", "x?y=1", "tok en"];
  for (const value of rejected) {
    const response = await bridge().handle({ callId: "c", query: "company", params: { companyId: value } });
    assert.equal(response.ok, false, `expected ${value} to be rejected`);
    assert.match((response as { error: string }).error, /unsupported value/);
  }
});

// `encodeURIComponent` does not encode ".", so a bare dot segment used to survive substitution
// and let `new URL()` normalize the template's own fixed segments away — e.g.
// task_events{companyId:".."} resolved to /api/company/tasks/:taskId/events, a real route with
// no company scoping, with the bearer attached. Neither may ever reach the network again.
test("refuses dot-segment parameters that would normalize the template away", async () => {
  for (const value of ["..", ".", "..."]) {
    for (const query of ["company", "dashboard", "tasks"]) {
      const response = await bridge().handle({ callId: "c", query, params: { companyId: value } });
      assert.equal(response.ok, false, `expected ${query}{companyId:"${value}"} to be rejected`);
      assert.match((response as { error: string }).error, /unsupported value/);
    }
  }
});

test("a dot-segment cannot escape a two-placeholder template", async () => {
  const { calls, impl } = recordingFetch();
  const escapes = [
    { query: "task_events", params: { companyId: "..", taskId: "11111111-1111-1111-1111-111111111111" } },
    { query: "run_events", params: { companyId: "..", runId: ".." } },
    { query: "agent_run", params: { companyId: "..", runId: "admin-export" } },
  ];
  for (const { query, params } of escapes) {
    const response = await bridge({}, impl).handle({ callId: "c", query, params });
    assert.equal(response.ok, false, `expected ${query} to be rejected`);
  }
  assert.deepEqual(calls, [], "no escaping request may reach the network");
});

test("every resolved request stays under its own query template", async () => {
  const { calls, impl } = recordingFetch();
  await bridge({}, impl).handle({ callId: "c", query: "tasks", params: { limit: 5 } });
  assert.equal(calls.length, 1);
  assert.equal(new URL(calls[0].url).pathname, `/api/company/companies/${COMPANY}/tasks`);
});

test("fills the company id from configuration and encodes it into the path", async () => {
  const { calls, impl } = recordingFetch();
  await bridge({}, impl).read("tasks", { limit: 25 });
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, `http://127.0.0.1:3847/api/company/companies/${COMPANY}/tasks?limit=25`);
});

test("drops unknown search parameters instead of forwarding them", async () => {
  const { calls, impl } = recordingFetch();
  await bridge({}, impl).read("tasks", { limit: 5, confirm: "true", actor: "root" });
  assert.equal(calls[0].url, `http://127.0.0.1:3847/api/company/companies/${COMPANY}/tasks?limit=5`);
});

test("coerces numeric search parameters and rejects non-numbers", async () => {
  const { calls, impl } = recordingFetch();
  const client = bridge({}, impl);
  await client.read("tasks", { limit: "40" });
  assert.match(calls[0].url, /limit=40$/);
  await assert.rejects(() => client.read("tasks", { limit: "many" }), /must be a number/);
});

test("sends the bearer token but never leaks it to the caller", async () => {
  const { calls, impl } = recordingFetch();
  await bridge({}, impl).read("health");
  assert.equal(calls[0].headers.authorization, "Bearer bearer-token");
});

test("attaches the principal credential only for its own company", async () => {
  const { calls, impl } = recordingFetch();
  const client = bridge(
    { principalToken: "principal", principalCompanyId: COMPANY, defaultCompanyId: COMPANY },
    impl,
  );
  await client.read("dashboard", {});
  assert.equal(calls[0].headers["x-hsm-principal-token"], "principal");

  const other = "22222222-2222-2222-2222-222222222222";
  await client.read("dashboard", { companyId: other });
  assert.equal(calls[1].headers["x-hsm-principal-token"], undefined);
});

// Company OS answers the company list only for a principal bound to a company; the transport
// bearer alone is refused. The list is scoped to the principal's company, never to a caller param.
test("the company list carries the bound principal and its company", async () => {
  const { calls, impl } = recordingFetch({ companies: [] });
  const other = "22222222-2222-2222-2222-222222222222";
  const client = bridge(
    { principalToken: "principal", principalCompanyId: COMPANY, defaultCompanyId: other },
    impl,
  );
  await client.read("companies", { companyId: other });
  assert.equal(new URL(calls[0].url).pathname, "/api/company/companies");
  assert.equal(calls[0].headers["x-hsm-principal-token"], "principal");
  assert.equal(calls[0].headers["x-hsm-principal-company-id"], COMPANY);
});

test("surfaces a non-2xx response as an error rather than resolving with the body", async () => {
  const impl = (async () => new Response("forbidden", { status: 403 })) as unknown as typeof fetch;
  const response = await bridge({}, impl).handle({ callId: "c", query: "health" });
  assert.equal(response.ok, false);
  assert.match((response as { error: string }).error, /HTTP 403/);
});

test("requires a company id when none is configured", async () => {
  const response = await bridge({ defaultCompanyId: undefined }).handle({ callId: "c", query: "tasks" });
  assert.equal(response.ok, false);
  assert.match((response as { error: string }).error, /companyId" is required/);
});

test("local project reads expose bounded files and Beads without network access", async () => {
  const root = await mkdtemp(path.join(tmpdir(), "attune-project-"));
  await mkdir(path.join(root, ".beads"), { recursive: true });
  await mkdir(path.join(root, "src"), { recursive: true });
  await mkdir(path.join(root, "node_modules", "ignored"), { recursive: true });
  await writeFile(path.join(root, "src", "main.ts"), "export const answer = 42;\n");
  await writeFile(path.join(root, "node_modules", "ignored", "index.js"), "nope");
  await writeFile(
    path.join(root, ".beads", "issues.jsonl"),
    `${JSON.stringify({ id: "demo-1", title: "Ship board", status: "in_progress", priority: 1 })}\n`,
  );

  const fetchImpl = (async () => {
    throw new Error("local reads must not use fetch");
  }) as unknown as typeof fetch;
  const client = bridge({ projectRoot: root }, fetchImpl);
  const tasks = (await client.read("beads_tasks")) as { tasks: Array<Record<string, unknown>> };
  assert.deepEqual(tasks.tasks[0], {
    id: "demo-1",
    title: "Ship board",
    status: "in_progress",
    priority: 1,
    issue_type: undefined,
    assignee: undefined,
    external_ref: undefined,
    labels: undefined,
    updated_at: undefined,
    dependency_count: undefined,
    source_repo: undefined,
    source_repo_path: undefined,
  });
  const files = (await client.read("project_files")) as { files: Array<{ path: string }> };
  assert.ok(files.files.some((entry) => entry.path === "src/main.ts"));
  assert.ok(!files.files.some((entry) => entry.path.startsWith("node_modules")));
  const file = (await client.read("project_file", { path: "src/main.ts" })) as { content: string };
  assert.match(file.content, /answer = 42/);
  await assert.rejects(() => client.read("project_file", { path: "../outside" }), /escapes/);
});

test("local Bead detail returns a bounded newest-first history", async () => {
  const root = await mkdtemp(path.join(tmpdir(), "attune-bead-detail-"));
  await mkdir(path.join(root, ".beads"), { recursive: true });
  const comments = Array.from({ length: 12 }, (_value, index) => ({
    id: index + 1,
    author: index % 2 === 0 ? "codex" : "cno",
    text: `Update ${index + 1}`,
    created_at: `2026-08-08T${String(index).padStart(2, "0")}:00:00Z`,
  }));
  await writeFile(
    path.join(root, ".beads", "issues.jsonl"),
    `${JSON.stringify({
      id: "demo-1",
      title: "Ship detail inspector",
      status: "in_progress",
      updated_at: "2026-08-08T12:00:00Z",
      comments,
    })}\n`,
  );

  const detail = (await bridge({ projectRoot: root }).read("bead_detail", { issueId: "demo-1" })) as {
    history: Array<{ text: string }>;
    latestUpdate: { text: string };
  };
  assert.equal(detail.history.length, 8);
  assert.equal(detail.history[0].text, "Update 12");
  assert.equal(detail.history[7].text, "Update 5");
  assert.equal(detail.latestUpdate.text, "Update 12");
});

test("local Bead detail resolves unfinished blocking dependencies", async () => {
  const root = await mkdtemp(path.join(tmpdir(), "attune-bead-blockers-"));
  await mkdir(path.join(root, ".beads"), { recursive: true });
  const issues = [
    {
      id: "demo-1",
      title: "Ship detail inspector",
      status: "in_progress",
      dependencies: [
        { depends_on_id: "demo-open", type: "blocks" },
        { depends_on_id: "demo-done", type: "blocks" },
        { depends_on_id: "demo-related", type: "related" },
      ],
    },
    { id: "demo-open", title: "Verify live click", status: "open" },
    { id: "demo-done", title: "Add bridge read", status: "closed" },
    { id: "demo-related", title: "Polish styles", status: "open" },
  ];
  await writeFile(
    path.join(root, ".beads", "issues.jsonl"),
    `${issues.map((issue) => JSON.stringify(issue)).join("\n")}\n`,
  );

  const detail = (await bridge({ projectRoot: root }).read("bead_detail", { issueId: "demo-1" })) as {
    blockers: Array<Record<string, unknown>>;
  };
  assert.deepEqual(detail.blockers, [
    { id: "demo-open", title: "Verify live click", status: "open", type: "blocks" },
  ]);
});

test("local Bead detail derives the next action from the latest update", async () => {
  const root = await mkdtemp(path.join(tmpdir(), "attune-bead-next-"));
  await mkdir(path.join(root, ".beads"), { recursive: true });
  await writeFile(
    path.join(root, ".beads", "issues.jsonl"),
    `${JSON.stringify({
      id: "demo-1",
      title: "Ship detail inspector",
      status: "in_progress",
      comments: [
        {
          author: "codex",
          text: "CHECKPOINT: the bridge is green. Remaining: click a card and run the live smoke.",
          created_at: "2026-08-08T18:00:00Z",
        },
      ],
    })}\n`,
  );

  const detail = (await bridge({ projectRoot: root }).read("bead_detail", { issueId: "demo-1" })) as {
    nextAction: string;
  };
  assert.equal(detail.nextAction, "Remaining: click a card and run the live smoke.");
});

test("Codex project ids resolve through the host-owned project registry", async () => {
  const container = await mkdtemp(path.join(tmpdir(), "attune-codex-projects-"));
  const alpha = path.join(container, "alpha");
  const beta = path.join(container, "beta");
  for (const [root, id] of [
    [alpha, "alpha-1"],
    [beta, "beta-1"],
  ]) {
    await mkdir(path.join(root, ".beads"), { recursive: true });
    await writeFile(
      path.join(root, ".beads", "issues.jsonl"),
      `${JSON.stringify({ id, title: `Task for ${id}`, status: "open" })}\n`,
    );
  }
  const stateFile = path.join(container, "codex-state.json");
  await writeFile(
    stateFile,
    JSON.stringify({
      "selected-project": { type: "local", projectId: "project-alpha" },
      "local-projects": {
        "project-alpha": { id: "project-alpha", name: "Alpha", rootPaths: [alpha] },
        "project-beta": { id: "project-beta", name: "Beta", rootPaths: [beta] },
      },
    }),
  );

  const client = bridge({ codexStateFile: stateFile });
  const selected = (await client.read("project")) as Record<string, unknown>;
  assert.deepEqual(selected, { projectId: "project-alpha", name: "Alpha", root: alpha });

  const betaTasks = (await client.read("beads_tasks", { projectId: "project-beta" })) as {
    root: string;
    tasks: Array<{ id: string }>;
  };
  assert.equal(betaTasks.root, beta);
  assert.equal(betaTasks.tasks[0].id, "beta-1");

  await assert.rejects(
    () => client.read("project_files", { projectId: "project-unknown" }),
    /not present in the Codex project registry/,
  );
});

test("a registered Codex project without a Beads ledger returns an empty board", async () => {
  const container = await mkdtemp(path.join(tmpdir(), "attune-codex-no-beads-"));
  const projectRoot = path.join(container, "plain-project");
  await mkdir(projectRoot, { recursive: true });
  const stateFile = path.join(container, "codex-state.json");
  await writeFile(
    stateFile,
    JSON.stringify({
      "selected-project": { type: "local", projectId: "plain" },
      "local-projects": {
        plain: { id: "plain", name: "Plain project", rootPaths: [projectRoot] },
      },
    }),
  );

  const result = (await bridge({ codexStateFile: stateFile }).read("beads_tasks")) as {
    tasks: unknown[];
    ledgerPresent: boolean;
  };
  assert.deepEqual(result.tasks, []);
  assert.equal(result.ledgerPresent, false);
});
