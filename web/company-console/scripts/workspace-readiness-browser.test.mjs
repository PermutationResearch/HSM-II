import assert from "node:assert/strict";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { chromium } from "playwright";
import { projectWorkspaceReadiness } from "../app/lib/workspace-readiness.ts";
import { invokeCompanyOsAction } from "../../../services/company-os-mcp-server/src/action-system.ts";

const baseUrl = process.env.HSM_CONSOLE_URL;
const executablePath = process.env.HSM_CHROME_EXECUTABLE;
const companyId = "11111111-1111-4111-8111-111111111111";
const checkedAt = "2026-10-09T12:00:00Z";
const evidence = { source: "deterministic_runtime_observation", observedAt: checkedAt };
const dimensions = [
  "service_health",
  "company_login",
  "selected_company",
  "provider_account",
  "model_access",
  "worker_credentials",
];
const baseline = () => ({
  checkedAt,
  observations: Object.fromEntries(
    dimensions.map((id) => [id, { status: "verified", message: "Live check verified", evidence }]),
  ),
});
const diagnostic = (kind, message) => ({
  kind,
  status: "failed",
  message,
  affectedServices: kind === "renderer" ? ["Console views"] : ["API", "Console", "workers"],
  permittedAction: "inspect",
});
const scenarios = [
  {
    name: "wrong-account login",
    snapshot: projectWorkspaceReadiness({
      ...baseline(),
      provider: {
        expectedAccount: "paid@example.com",
        actualAccount: "free@example.com",
        modelOutcome: "reply",
        evidence,
      },
    }),
    failed: "provider_account",
    visible: "Provider is connected to a different account; reconnect the selected account",
  },
  {
    name: "exhausted quota",
    snapshot: projectWorkspaceReadiness({
      ...baseline(),
      provider: {
        expectedAccount: "paid@example.com",
        actualAccount: "paid@example.com",
        modelOutcome: "quota_exhausted",
        evidence,
      },
    }),
    failed: "model_access",
    visible: "Selected provider account has exhausted its quota",
  },
  {
    name: "stale launcher lock",
    snapshot: projectWorkspaceReadiness({
      ...baseline(),
      recovery: [
        {
          ...diagnostic("launcher_lock", "Stale launcher lock: owning process no longer exists"),
          ownerPid: 99999999,
          ownerAlive: false,
        },
      ],
    }),
    recovery: "Stale launcher lock: owning process no longer exists",
    ownerPid: 99999999,
  },
  {
    name: "missing migration source",
    snapshot: projectWorkspaceReadiness({
      ...baseline(),
      recovery: [
        {
          ...diagnostic(
            "migration_sources",
            "Startup references missing migration sources: 20261001101000__operator_notice_targets.sql",
          ),
          traceRef: "fixture-startup.log",
        },
      ],
    }),
    recovery:
      "Startup references missing migration sources: 20261001101000__operator_notice_targets.sql",
  },
  {
    name: "disconnected services",
    snapshot: projectWorkspaceReadiness({
      ...baseline(),
      observations: {
        ...baseline().observations,
        service_health: {
          status: "failed",
          message: "API/database unavailable; console responded",
          evidence,
        },
      },
    }),
    failed: "service_health",
    visible: "API/database unavailable; console responded",
  },
  {
    name: "renderer restart",
    snapshot: projectWorkspaceReadiness({
      ...baseline(),
      observations: {
        ...baseline().observations,
        service_health: {
          status: "failed",
          message: "API/database healthy; console unavailable",
          evidence,
        },
      },
      recovery: [
        diagnostic(
          "renderer",
          "Console renderer is unavailable; refresh after the supervisor recovers it",
        ),
      ],
    }),
    failed: "service_health",
    visible: "API/database healthy; console unavailable",
    recover: projectWorkspaceReadiness({
      checkedAt,
      observations: {
        service_health: {
          status: "verified",
          message: "API, database and console responded",
          evidence,
        },
      },
      recovery: [
        {
          ...diagnostic(
            "renderer",
            "Console renderer responded; this does not prove a successful chat reply",
          ),
          status: "verified",
        },
      ],
    }),
  },
];

test(
  "Operate readiness renders deterministic failures and awaited runtime completion",
  {
    skip: !baseUrl || !executablePath,
    timeout: 120_000,
  },
  async (t) => {
    const browser = await chromium.launch({ headless: true, executablePath });
    const context = await browser.newContext({ viewport: { width: 390, height: 900 } });
    const page = await context.newPage();
    const errors = [],
      completions = [],
      mutations = [];
    let activeSnapshot = scenarios[0].snapshot;
    let releaseProbe = null;
    let probeStarted;
    page.on("pageerror", (error) => errors.push(error.message));
    const json = (route, payload, status = 200) =>
      route.fulfill({ status, contentType: "application/json", body: JSON.stringify(payload) });
    await page.route("**/api/**", async (route) => {
      const request = route.request(),
        path = new URL(request.url()).pathname;
      if (request.method() !== "GET") {
        mutations.push({ path, method: request.method() });
        return json(route, { error: "readiness must not mutate execution" }, 405);
      }
      if (path === "/api/workspace-control") {
        const snapshot = activeSnapshot;
        const handle = invokeCompanyOsAction(
          { action: "cockpit.refresh" },
          {
            refreshCockpit: () =>
              new Promise((resolve) => {
                releaseProbe = () => resolve(snapshot);
                probeStarted?.();
              }),
            dispatchCommand: async () => {
              throw new Error("scenario must not dispatch a command");
            },
          },
        );
        const completion = await handle.completion;
        completions.push(completion);
        return json(route, completion);
      }
      if (path === "/api/human-access/memberships")
        return json(route, {
          companies: [{ id: companyId, slug: "fixture", display_name: "Fixture company" }],
        });
      if (path === "/api/company-session")
        return json(route, {
          active: true,
          company_id: companyId,
          principal: "fixture human",
          role: "owner",
        });
      if (path.endsWith("/companies"))
        return json(route, {
          companies: [
            {
              id: companyId,
              slug: "fixture",
              display_name: "Fixture company",
              created_at: "2026-10-09",
            },
          ],
        });
      if (path.endsWith("/health"))
        return json(route, { postgres_configured: true, postgres_ok: true });
      // Refresh awaits the operator inbox. A generic collection is rejected
      // by isHsmOperatorInbox and makes every scenario wait for query retries.
      if (path === `/api/company/companies/${companyId}/operator-inbox`)
        return json(route, {
          company_id: companyId,
          profile: {
            company_id: companyId,
            industry: "software",
            business_model: "services",
            channel_mix: [],
            compliance_level: "standard",
            size_tier: "team",
            inferred: false,
            profile_source: "fixture",
            metadata: {},
            created_at: checkedAt,
            updated_at: checkedAt,
          },
          lanes: [],
          counts: { tasks: 0, emails: 0, failures: 0, total: 0 },
          items: [],
        });
      return json(route, {
        agents: [],
        projects: [],
        artifacts: [],
        events: [],
        items: [],
        tasks: [],
        approvals: [],
        policies: [],
        tools: [],
        sessions: [],
      });
    });
    try {
      await page.goto(`${baseUrl}/workspace/operate`);
      const collapse = page.getByRole("button", {
        name: "Collapse workspace navigation",
        exact: true,
      });
      if (await collapse.isVisible()) await collapse.click();
      const panel = page.getByRole("region", { name: "Workspace control", exact: true });
      async function refresh(snapshot) {
        activeSnapshot = snapshot;
        const started = new Promise((resolve) => {
          probeStarted = resolve;
        });
        const before = completions.length;
        const response = page.waitForResponse(
          (response) => new URL(response.url()).pathname === "/api/workspace-control",
        );
        await panel.getByRole("button", { name: "Refresh cockpit", exact: true }).click();
        await started;
        assert.equal(
          await panel.getByRole("button", { name: "Checking…", exact: true }).isDisabled(),
          true,
        );
        assert.equal(
          completions.length,
          before,
          "Refresh must remain pending until its observation completes",
        );
        releaseProbe();
        await response;
        await panel.getByRole("button", { name: "Refresh cockpit", exact: true }).waitFor();
        const completion = completions.at(-1);
        assert.equal(
          completion.status,
          "succeeded",
          "A collected failure snapshot is a successful observation operation",
        );
        assert.equal(completion.evidence, "snapshot_observed");
        assert.equal(completion.chatReplyVerified, false);
        assert.equal(
          completion.data.ready,
          false,
          "Failure/recovery fixtures must not become full readiness",
        );
        assert.equal(completion.data.runtimeReady, snapshot.runtimeReady);
        await panel
          .getByRole("status")
          .filter({
            hasText: snapshot.runtimeReady
              ? "Services available; connection checks remain"
              : "Workspace needs recovery",
          })
          .waitFor();
      }
      for (const scenario of scenarios)
        await t.test(scenario.name, async () => {
          await refresh(scenario.snapshot);
          if (scenario.failed) {
            const check = scenario.snapshot.checks.find((check) => check.id === scenario.failed);
            await panel.getByText(`${check.label}: failed`, { exact: true }).waitFor();
            await panel.getByText(scenario.visible, { exact: true }).waitFor();
          }
          if (scenario.recovery) {
            if ((await panel.locator("details").getAttribute("open")) === null)
              await panel.getByText("Recovery evidence", { exact: true }).click();
            await panel.getByText(scenario.recovery, { exact: false }).waitFor();
            if (scenario.ownerPid)
              await panel
                .getByText(`Owner process ${scenario.ownerPid}`, { exact: false })
                .waitFor();
          }
          if (scenario.recover) {
            await refresh(scenario.recover);
            await panel.getByText("Service health: verified", { exact: true }).waitFor();
            for (const label of [
              "Company login",
              "Provider account",
              "Model access",
              "Worker credentials",
            ])
              await panel.getByText(`${label}: unknown`, { exact: true }).waitFor();
            assert.equal(completions.at(-1).data.runtimeReady, true);
          }
        });
      assert.deepEqual(
        mutations,
        [],
        "Readiness and recovery inspection must not launch, approve or restart execution",
      );
      assert.deepEqual(errors, []);
      assert.equal(
        await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth),
        false,
        "Mobile readiness view must not overflow",
      );
    } catch (error) {
      releaseProbe?.();
      console.error("Readiness browser URL", page.url());
      console.error("Readiness browser errors", errors);
      console.error((await page.locator("body").innerText()).slice(-5000));
      await page.screenshot({
        path: join(tmpdir(), "workspace-readiness-browser.png"),
        fullPage: true,
      });
      throw error;
    } finally {
      await context.close();
      await browser.close();
    }
  },
);
