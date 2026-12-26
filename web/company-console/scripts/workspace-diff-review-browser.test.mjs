import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";

const baseUrl = process.env.HSM_CONSOLE_URL;
const chromeExecutable = process.env.HSM_CHROME_EXECUTABLE;
const requireFromConsole = createRequire(new URL("../package.json", import.meta.url));
const { chromium } = requireFromConsole("playwright");

const IDS = {
  company: "11111111-1111-4111-8111-111111111111",
  task: "22222222-2222-4222-8222-222222222222",
  run: "33333333-3333-4333-8333-333333333333",
  artifact: "44444444-4444-4444-8444-444444444444",
};

const PATCH = `diff --git a/app/example.ts b/app/example.ts
--- a/app/example.ts
+++ b/app/example.ts
@@ -1 +1 @@
-export const state = "draft";
+export const state = "reviewed";
`;

const artifact = {
  id: IDS.artifact,
  company_id: IDS.company,
  publication_request_id: "55555555-5555-4555-8555-555555555555",
  repository_id: "66666666-6666-4666-8666-666666666666",
  repository_generation: 1,
  task_id: IDS.task,
  run_id: IDS.run,
  agent_id: "review-agent",
  workspace_generation: 7,
  workspace_slug: "review-workspace",
  backend: "git",
  root_content_digest: "f".repeat(64),
  vcs_commit_id: "c".repeat(40),
  vcs_change_id: null,
  patch: PATCH,
  patch_digest: "a".repeat(64),
  changed_file_proof: {},
  changed_file_proof_key: "b".repeat(64),
  workspace_capability_fingerprint: "9".repeat(64),
  files: [
    {
      path: "app/example.ts",
      file_lease_agent_id: "worker-1",
      disposition: "text",
      file_digest: "d".repeat(64),
      file_lease_generation: 3,
      file_lease_fence_digest: "e".repeat(64),
      anchor_len: 64,
      line_anchors: ["1".repeat(64)],
    },
  ],
};

const manifest = {
  schema: "company-os.diff-manifest/v1",
  patch_digest: "a".repeat(64),
  manifest_digest: "8".repeat(64),
  files: [
    {
      id: "file:example",
      old_path: "app/example.ts",
      new_path: "app/example.ts",
      display_path: "app/example.ts",
      status: "modified",
      binary: false,
      sensitive: false,
      sensitive_reasons: [],
      hunk_ids: ["hunk:example"],
    },
  ],
  hunks: [
    {
      id: "hunk:example",
      file_id: "file:example",
      old_start: 1,
      old_count: 1,
      new_start: 1,
      new_count: 1,
      header: "",
      physical_start_line: 4,
      physical_end_line: 6,
      additions: 1,
      deletions: 1,
      context_rows: 0,
    },
  ],
  changed_rows: 2,
  untrusted_patch_data: true,
};

const reviewMapPacket = {
  review_map_id: "88888888-8888-4888-8888-888888888888",
  projection_id: "99999999-9999-4999-8999-999999999999",
  patch_digest: artifact.patch_digest,
  manifest_digest: manifest.manifest_digest,
  map_digest: "7".repeat(64),
  manifest,
  review_map: {
    schema: "company-os.review-map/v1",
    projection_id: "99999999-9999-4999-8999-999999999999",
    review_artifact_id: IDS.artifact,
    patch_digest: artifact.patch_digest,
    manifest_digest: manifest.manifest_digest,
    summary: "The state transition changes the published workspace contract.",
    change_type: "behavioral",
    blast_radius: "workspace",
    focuses: [
      {
        id: "focus:state",
        title: "Published state transition",
        logical_flow: "draft → reviewed",
        explanation: "Confirm the transition is intentional and evidence-backed.",
        reviewer_questions: ["What proves the reviewed state is ready?"],
        risk: "high",
        risk_reasons: ["Changes externally visible state"],
        tags: ["state"],
        hunk_refs: ["hunk:example"],
        evidence: [
          {
            id: "evidence:missing",
            kind: "test",
            basis: "missing",
            summary: "No transition test was linked.",
          },
        ],
      },
    ],
    coverage: { covered_hunks: ["hunk:example"], uncovered_hunks: [], uncovered_files: [] },
    evidence_basis_counts: { observed: 0, inferred: 0, missing: 1 },
    authority: "intelligence_only",
  },
  progress: [],
  created_at: "2026-08-03T00:00:00Z",
  proof_fresh: true,
  usable_for_decision_support: true,
  authority: "intelligence_only",
  full_diff_authoritative: true,
};

const readinessPacket = {
  readiness_snapshot_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
  review_map_id: reviewMapPacket.review_map_id,
  projection_id: reviewMapPacket.projection_id,
  patch_digest: artifact.patch_digest,
  manifest_digest: manifest.manifest_digest,
  evidence_digest: "6".repeat(64),
  rules_digest: "5".repeat(64),
  evidence: [],
  rule_requirements: [],
  rule_results: [],
  readiness: {
    schema: "company-os.review-readiness/v1",
    artifact_proof: "fresh",
    high_risk_focuses_reviewed: false,
    unreviewed_high_risk_focuses: ["focus:state"],
    unresolved_blocking_findings: [],
    rule_requirements_satisfied: true,
    unsatisfied_rules: [],
    acceptance_criteria: {
      state: "missing",
      passed: 0,
      failed: 0,
      pending: 0,
      skipped: 0,
      stale: 0,
      missing: 1,
    },
    tests_and_gates: {
      state: "skipped",
      passed: 0,
      failed: 0,
      pending: 0,
      skipped: 1,
      stale: 0,
      missing: 0,
    },
    traces: { state: "passed", passed: 1, failed: 0, pending: 0, skipped: 0, stale: 0, missing: 0 },
    independent_verification: "missing",
    rollback_evidence: "missing",
    sensitive_paths: [],
    external_delivery: {
      state: "missing",
      passed: 0,
      failed: 0,
      pending: 0,
      skipped: 0,
      stale: 0,
      missing: 0,
    },
    unresolved_evidence_refs: [],
    blocking_reasons: [
      "acceptance_criteria_missing",
      "independent_verification_not_passed",
      "tests_or_gates_skipped",
    ],
    no_known_blockers: false,
    scalar_confidence: null,
    authority: "intelligence_only",
    approval_authority: false,
    task_mutation_authority: false,
    full_diff_authoritative: true,
  },
  created_at: "2026-08-03T00:00:01Z",
  proof_fresh: true,
  authority: "intelligence_only",
  approval_authority: false,
  task_mutation_authority: false,
  full_diff_authoritative: true,
};

const compiledReadingPacket = {
  reading_diff_id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
  projection_id: reviewMapPacket.projection_id,
  patch_digest: artifact.patch_digest,
  manifest_digest: manifest.manifest_digest,
  policy_digest: "4".repeat(64),
  compiler_protocol_version: "company-os.reading-diff-compiler/v1",
  plan_digest: "3".repeat(64),
  outcome_digest: "2".repeat(64),
  status: "compiled",
  plan: { operations: [] },
  outcome: {
    outcome: "reading",
    projection: {
      schema: "company-os.reading-diff/v1",
      patch_digest: artifact.patch_digest,
      manifest_digest: manifest.manifest_digest,
      summary: "The published state transition is the substantive change.",
      output:
        'READING DIFF — NON-APPLICABLE\n@@ state transition @@\n… 1 source row omitted …\n+export const state = "reviewed";\n',
      coordinate_map: [
        {
          output_line: 1,
          original_start_line: null,
          original_end_line: null,
          kind: "banner",
          file_id: null,
          hunk_id: null,
        },
        {
          output_line: 3,
          original_start_line: 4,
          original_end_line: 4,
          kind: "omission_marker",
          file_id: "file:example",
          hunk_id: "hunk:example",
        },
      ],
      retention: {
        original_changed_rows: 2,
        retained_changed_rows: 1,
        original_files: 1,
        represented_files: 1,
        original_hunks: 1,
        represented_hunks: 1,
        retained_changed_ratio: 0.5,
      },
      non_applicable: true,
      full_diff_authoritative: true,
      sensitive_compression_used: false,
      compiler_refusals: [],
    },
  },
  refusal: null,
  latency_ms: 241,
  output_tokens: 64,
  gateway_receipt: {
    ledger: "llm_gateway_events",
    provider_finished: true,
    provider_cached: false,
  },
  created_at: "2026-08-03T00:00:02Z",
  proof_fresh: true,
  authority: "intelligence_only",
  full_diff_authoritative: true,
  approval_authority: false,
  task_mutation_authority: false,
};

const fallbackReadingPacket = {
  ...compiledReadingPacket,
  status: "refused",
  plan: null,
  outcome: {
    outcome: "full_diff_fallback",
    patch_digest: artifact.patch_digest,
    refusal: "Model plan referenced an invented hunk.",
    reading_rendered: false,
    full_diff_authoritative: true,
  },
  refusal: "Model plan referenced an invented hunk.",
};

test(
  "browser smoke: governed review loads proof, refuses unsupported selection, and retries one idempotent annotation",
  {
    skip: !baseUrl || !chromeExecutable,
    timeout: 60_000,
  },
  async () => {
    const browser = await chromium.launch({ headless: true, executablePath: chromeExecutable });
    const context = await browser.newContext({
      viewport: { width: 390, height: 900 },
      reducedMotion: "reduce",
    });
    const page = await context.newPage();
    const logs = [];
    const externalRequests = [];
    const annotationBodies = [];
    const submissionBodies = [];
    const focusProgressBodies = [];
    let serverAnnotations = [];
    let readingPacket = compiledReadingPacket;
    const origin = new URL(baseUrl).origin;

    page.on("console", (message) => {
      if (["error", "warning"].includes(message.type()))
        logs.push(`${message.type()}: ${message.text()}`);
    });
    page.on("pageerror", (error) => logs.push(`pageerror: ${error.message}`));
    page.on("request", (request) => {
      const url = new URL(request.url());
      if (url.origin !== origin && url.protocol !== "data:") externalRequests.push(request.url());
    });
    // The workspace shell loads the active membership before it keeps the
    // review route mounted. Use the same company as the governed artifact.
    const company = {
      id: IDS.company,
      slug: "fixture",
      display_name: "Fixture company",
      created_at: "2026-08-03",
    };
    const shell = new Map([
      ["/api/human-access/memberships", { companies: [company] }],
      [
        "/api/company-session",
        { active: true, company_id: IDS.company, principal: "reviewer", role: "owner" },
      ],
      ["/api/company/companies", { companies: [company] }],
      [`/api/company/companies/${IDS.company}/projects`, { projects: [] }],
      [`/api/company/companies/${IDS.company}/agents`, { agents: [] }],
      ["/api/company/health", { status: "ok", postgres_configured: true, postgres_ok: true }],
    ]);
    await page.route(
      (url) => url.origin === origin && shell.has(url.pathname),
      async (route) => {
        if (route.request().method() !== "GET") return route.continue();
        await route.fulfill({ json: shell.get(new URL(route.request().url()).pathname) });
      },
    );
    await page.route(
      (url) => url.pathname.includes(`/review-artifacts/${IDS.artifact}`),
      async (route) => {
        const pathname = new URL(route.request().url()).pathname;
        if (pathname.endsWith("/intelligence/readiness") && route.request().method() === "GET") {
          await route.fulfill({
            status: 200,
            contentType: "application/json",
            body: JSON.stringify(readinessPacket),
          });
          return;
        }
        if (pathname.endsWith("/intelligence/reading-diff") && route.request().method() === "GET") {
          await route.fulfill({
            status: 200,
            contentType: "application/json",
            body: JSON.stringify(readingPacket),
          });
          return;
        }
        if (pathname.endsWith("/intelligence/review-map") && route.request().method() === "GET") {
          await route.fulfill({
            status: 200,
            contentType: "application/json",
            body: JSON.stringify(reviewMapPacket),
          });
          return;
        }
        if (
          pathname.includes("/intelligence/review-map/focuses/") &&
          route.request().method() === "PATCH"
        ) {
          const body = route.request().postDataJSON();
          focusProgressBodies.push(body);
          await route.fulfill({
            status: 200,
            contentType: "application/json",
            body: JSON.stringify({
              progress: {
                focus_id: "focus:state",
                status: body.status,
                status_reason: body.status_reason,
                reviewed_by: "reviewer",
                reviewed_at: body.status === "reviewed" ? "2026-08-03T00:01:00Z" : null,
                updated_at: "2026-08-03T00:01:00Z",
              },
              authority: "intelligence_only",
              approval_authority: false,
              task_mutation_authority: false,
            }),
          });
          return;
        }
        if (route.request().method() === "GET") {
          if (pathname.endsWith("/annotations")) {
            await route.fulfill({
              status: 200,
              contentType: "application/json",
              body: JSON.stringify({
                annotations: serverAnnotations,
                authority: "annotation_only",
              }),
            });
          } else {
            await route.fulfill({
              status: 200,
              contentType: "application/json",
              body: JSON.stringify({ artifact }),
            });
          }
          return;
        }
        const body = route.request().postDataJSON();
        assert.equal(route.request().method(), "POST");
        if (pathname.endsWith(`/annotations/${serverAnnotations[0]?.id}/submit`)) {
          submissionBodies.push(body);
          if (submissionBodies.length === 1) {
            await route.fulfill({ status: 503, json: { error: "transient submission failure" } });
            return;
          }
          serverAnnotations[0].lifecycle = "submitted";
          await route.fulfill({ json: { annotation: serverAnnotations[0] } });
          return;
        }
        assert.ok(pathname.endsWith("/annotations"));
        annotationBodies.push(body);
        if (annotationBodies.length === 1) {
          await route.fulfill({
            status: 503,
            contentType: "application/json",
            body: JSON.stringify({ error: "transient broker readback failure" }),
          });
          return;
        }
        serverAnnotations = [
          {
            id: "77777777-7777-4777-8777-777777777777",
            review_artifact_id: IDS.artifact,
            author_idempotency_key: body.author_idempotency_key,
            principal: "reviewer",
            lifecycle: "draft",
            path: "app/example.ts",
            file_digest: "d".repeat(64),
            start_line: 1,
            end_line: 1,
            comment: "Rotate [redacted] before merging.",
            delivery: { state: "not_delivered" },
            authority: "annotation_only",
          },
        ];
        await route.fulfill({
          status: 201,
          contentType: "application/json",
          body: JSON.stringify({
            annotation: {
              id: "77777777-7777-4777-8777-777777777777",
              review_artifact_id: IDS.artifact,
              lifecycle: "draft",
              path: "app/example.ts",
              file_digest: "d".repeat(64),
              start_line: 1,
              end_line: 1,
              created: true,
              transitioned: false,
              authority: "annotation_only",
            },
            governance: {
              scope: "company_os:tasks",
              principal: "reviewer",
              approval_authority: false,
              task_mutation_authority: false,
            },
          }),
        });
      },
    );

    try {
      const query = new URLSearchParams({
        companyId: IDS.company,
        taskId: IDS.task,
        runId: IDS.run,
        artifactId: IDS.artifact,
      });
      await page.goto(`${baseUrl.replace(/\/$/, "")}/workspace/review?${query}`, {
        waitUntil: "domcontentloaded",
        timeout: 15_000,
      });

      await page.getByText("broker-authoritative").waitFor({ timeout: 10_000 });
      const collapseNavigation = page.getByRole("button", {
        name: "Collapse workspace navigation",
      });
      await collapseNavigation.focus();
      await page.keyboard.press("Enter");
      await page.getByLabel("Workspace navigation collapsed").waitFor({ timeout: 5_000 });
      await page.getByRole("heading", { name: "Review Map" }).waitFor({ timeout: 5_000 });
      await page.getByRole("heading", { name: "Decision readiness" }).waitFor({ timeout: 5_000 });
      assert.ok(await page.getByText("acceptance criteria missing").count());
      assert.ok(await page.getByText(/Scalar confidence: intentionally absent/).count());
      assert.ok(
        await page
          .getByText("The state transition changes the published workspace contract.")
          .count(),
      );
      await page.getByRole("button", { name: "Reading Diff · advisory" }).click();
      await page.getByRole("heading", { name: "Reading Diff" }).waitFor({ timeout: 5_000 });
      assert.ok(await page.getByText("1/2 changed rows retained").count());
      assert.ok(
        await page
          .getByText("Compiler-rendered inert text. It cannot be applied as a patch.")
          .count(),
      );
      assert.ok(await page.getByText(/Gateway receipt: llm_gateway_events/).count());
      await page.getByRole("button", { name: /Reading line 3 → source 4/ }).click();
      await page
        .getByText(/Opened authoritative source at physical diff line/)
        .waitFor({ timeout: 5_000 });
      assert.ok(await page.getByText(/app\/example\.ts/).count());
      readingPacket = fallbackReadingPacket;
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.getByRole("button", { name: "Reading Diff · advisory" }).click();
      await page
        .getByRole("heading", { name: "Reading Diff unavailable—safe fallback active" })
        .waitFor({ timeout: 5_000 });
      assert.ok(await page.getByText("No partial model output was rendered.").count());
      await page.getByRole("button", { name: "Open Full Diff" }).click();
      readingPacket = compiledReadingPacket;
      await page.getByRole("button", { name: "Overview" }).click();
      await page.getByRole("button", { name: "Start review" }).focus();
      await page.keyboard.press("Enter");
      await page.getByText(/in progress/).waitFor({ timeout: 5_000 });
      await page.getByRole("button", { name: "Mark reviewed" }).click();
      await page.getByText(/1\/1 reviewed/).waitFor({ timeout: 5_000 });
      assert.deepEqual(
        focusProgressBodies.map((body) => body.status),
        ["in_progress", "reviewed"],
      );
      await page.getByRole("button", { name: "Inspect exact hunks" }).click();
      await page.getByText("Task-focused exact projection").waitFor({ timeout: 5_000 });
      await page.getByRole("button", { name: "Full Diff · authoritative" }).click();
      assert.ok(await page.getByText("Select a contiguous additions-side line range").count());
      assert.equal(await page.getByLabel("Review annotation comment").isDisabled(), true);

      const painted = await page.waitForFunction(
        () => {
          const pre = document
            .querySelector('[aria-label="Unified broker patch preview"] diffs-container')
            ?.shadowRoot?.querySelector("pre");
          return pre && /draft|reviewed/.test(pre.textContent ?? "") ? true : null;
        },
        { timeout: 10_000 },
      );
      assert.equal(await painted.jsonValue(), true);

      await page.evaluate(() => {
        const root = document.querySelector(
          '[aria-label="Unified broker patch preview"] diffs-container',
        )?.shadowRoot;
        const number = root?.querySelector(
          '[data-column-number="1"][data-line-type="change-addition"]',
        );
        if (!(number instanceof HTMLElement)) throw new Error("addition line number not rendered");
        number.dispatchEvent(
          new PointerEvent("pointerdown", {
            bubbles: true,
            composed: true,
            pointerId: 1,
            button: 0,
          }),
        );
        number.dispatchEvent(
          new PointerEvent("pointerup", { bubbles: true, composed: true, pointerId: 1, button: 0 }),
        );
      });
      await page.getByText("Exact additions-side proof selected.").waitFor({ timeout: 5_000 });
      // An all-zero test value exercises the live-key prefix without storing a token.
      const comment = `Rotate sk_live_${"0".repeat(32)} before merging.`;
      await page.getByLabel("Review annotation comment").fill(comment);
      await page.getByRole("button", { name: "Save draft", exact: true }).click();
      await page.getByText("transient broker readback failure").waitFor({ timeout: 5_000 });
      await page.getByRole("button", { name: "Retry draft", exact: true }).click();
      await page.getByText(/Staged draft/).waitFor({ timeout: 5_000 });
      const submit = page.getByRole("button", { name: "Submit staged annotation", exact: true });
      await submit.click();
      await page
        .getByText("transient submission failure", { exact: false })
        .waitFor({ timeout: 5_000 });
      await submit.click();
      await page.getByText(/Submitted inert annotation/).waitFor({ timeout: 5_000 });
      assert.equal(annotationBodies.length, 2);
      assert.equal(annotationBodies[0].comment, comment);
      assert.deepEqual(annotationBodies[0], annotationBodies[1]);
      assert.equal(
        annotationBodies[0].author_idempotency_key,
        annotationBodies[1].author_idempotency_key,
      );
      assert.ok(annotationBodies[0].author_idempotency_key);
      assert.equal(submissionBodies.length, 2);
      assert.ok(submissionBodies[0].submission_idempotency_key);
      assert.equal(
        submissionBodies[0].submission_idempotency_key,
        submissionBodies[1].submission_idempotency_key,
      );
      assert.equal(annotationBodies[0].side, "additions");

      await page.reload({ waitUntil: "domcontentloaded" });
      await page.getByText("Rotate [redacted] before merging.").waitFor({ timeout: 10_000 });
      assert.equal(await page.getByText("Prepare canonical delivery").count(), 1);
      assert.equal(await page.getByText(/No durable annotations/).count(), 0);
      assert.equal(await page.getByText(/sk_live_/).count(), 0);
      assert.equal(
        await page.getByRole("link", { name: "Open governed approvals" }).getAttribute("href"),
        `/workspace/approvals?focus=${IDS.task}`,
        "approval/reject must re-enter governance correlated to the reviewed artifact task",
      );

      await page.getByRole("button", { name: "Full Diff · authoritative" }).click();
      await page.getByRole("tab", { name: "Split" }).click();
      assert.ok(await page.getByLabel("Split broker patch preview").count());
      assert.equal(
        await page.evaluate(
          () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
        ),
        0,
      );
      assert.deepEqual(externalRequests, []);
      assert.equal(
        logs.filter((entry) => entry.includes("status of 503")).length,
        2,
        "each deliberate transient refusal should be visible once",
      );
      assert.deepEqual(
        logs.filter((entry) => !entry.includes("status of 503")),
        [],
      );
    } finally {
      await browser.close();
    }
  },
);
