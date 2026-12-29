import { installBrowserCompanySession } from "./browser-company-session.mjs";
import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";

const baseUrl = process.env.HSM_CONSOLE_URL;
const chromeExecutable = process.env.HSM_CHROME_EXECUTABLE;
const chromeCdpUrl = process.env.HSM_CHROME_CDP_URL;
const requireFromConsole = createRequire(new URL("../package.json", import.meta.url));
const { chromium } = requireFromConsole("playwright");

const companyId = "11111111-1111-4111-8111-111111111111";
const scenarioId = "33333333-3333-4333-8333-333333333333";

/**
 * Presentation proof for the Scenario Lab workflow-economics report and
 * comparison surface (bead hsm-scenario-lab-workflow-economics-6jr.9).
 *
 * Receipt integrity, tenancy, and calculator authority are covered by the Rust
 * live-PostgreSQL tests; the numeric read model is covered by
 * scenario-economics-model.test.mjs. This test pins what a real browser renders:
 * accessible structure, keyboard-driven comparison, explicit unknown/partial
 * states, a quiet hydration pass, and no horizontal overflow on mobile.
 */

const MONEY = { kind: "money", currency: "USD" };
const COUNT = { kind: "count", entity: "workflows" };
const CALCULATED_AT = "2026-07-20T12:00:00Z";

function output(metric, decimal, unit, explanation) {
  return {
    metric,
    value:
      decimal === null
        ? { state: "unknown", reason: "not_settled", detail: "spend has not settled" }
        : { state: "known", decimal },
    unit,
    as_of: CALCULATED_AT,
    confidence: "verified",
    derivation: {
      formula_version: "workflow-economics.formula.v1",
      input_digest: "sha256:input",
      input_source_ids: ["spend:1"],
    },
    explanation,
    rounding_policy: "half_even_scale_2",
  };
}

function input(metric, decimal, unit, sourceId, provenance) {
  return {
    metric,
    value:
      decimal === null
        ? { state: "unknown", reason: "not_settled", detail: "spend has not settled" }
        : { state: "known", decimal },
    unit,
    source: { provenance, source_type: "spend_events", source_id: sourceId, derivation: null },
    as_of: "2026-07-19T12:00:00Z",
    confidence: "verified",
  };
}

function analysis({ formulaVersion, totalCost, snapshotDigest }) {
  return {
    status: "completed",
    method: "workflow_economics",
    specification: {
      contract: {
        contract_version: "workflow-economics.contract.v1",
        formula_version: formulaVersion,
        reporting_currency: "USD",
        identity: { company_id: companyId, workflow_key: "invoice-intake", workflow_version: "7" },
        observation: { as_of: "2026-07-19T23:59:59Z" },
        inputs: [
          input("workflow_volume", "100", COUNT, "runs:1", "observed"),
          input("customer_value_per_workflow", "10.00", MONEY, "value:1", "estimated"),
          input("variable_cost_per_workflow", null, MONEY, "spend:1", "observed"),
        ],
      },
      evidence_snapshot_id: "22222222-2222-4222-8222-222222222222",
      evidence_snapshot_digest: snapshotDigest,
      currency_scale: 2,
    },
    evidence_snapshot_id: "22222222-2222-4222-8222-222222222222",
    evidence_snapshot_digest: snapshotDigest,
    formula_version: formulaVersion,
    calculator: {
      receipt_version: "workflow-economics.receipt.v1",
      workflow_key: "invoice-intake",
      workflow_version: "7",
      scenario_key: "baseline",
      formula_version: formulaVersion,
      input_digest: "sha256:input",
      evidence_snapshot_digest: snapshotDigest,
      output_digest: "sha256:output",
      reporting_currency: "USD",
      observation_as_of: "2026-07-19T23:59:59Z",
      calculated_at: CALCULATED_AT,
      calculation_authority: "deterministic_engine",
      outputs: [
        output("contribution_per_workflow", "4.50", MONEY, "value minus fully loaded cost"),
        output("total_cost", totalCost, MONEY, "variable plus fixed cost"),
        output("cost_per_successful_workflow", null, MONEY, "successful workflow count is unknown"),
        output("break_even_volume", "122", COUNT, "fixed cost divided by contribution"),
      ],
    },
    sensitivity: {
      sensitivity_version: "workflow-economics.sensitivity.v1",
      scenario_key: "baseline",
      band_semantics: "low/base/high",
      axes: [{ axis_key: "volume", dimension: "workflow_volume", points: [] }],
      failure_policy: { completeness: "allow_assumptions" },
      cells: [
        {
          coordinates: [
            {
              axis_key: "volume",
              dimension: "workflow_volume",
              point_key: "low",
              band: "low",
              axis_value: "50",
              unit: COUNT,
              overrides: [],
              procurement_delay_seconds: null,
              discontinuous_from_previous: false,
            },
          ],
          assumptions_digest: "sha256:assume-low",
          calculator_input_digest: "sha256:in-low",
          calculator_output_digest: "sha256:out-low",
          completeness: "complete_observed",
          failures: ["margin_below_target"],
          receipt: { outputs: [output("contribution_per_workflow", "-1.00", MONEY, "low band")] },
        },
        {
          coordinates: [
            {
              axis_key: "volume",
              dimension: "workflow_volume",
              point_key: "high",
              band: "high",
              axis_value: "200",
              unit: COUNT,
              overrides: [],
              procurement_delay_seconds: null,
              discontinuous_from_previous: true,
            },
          ],
          assumptions_digest: "sha256:assume-high",
          calculator_input_digest: "sha256:in-high",
          calculator_output_digest: "sha256:out-high",
          completeness: "partial",
          failures: [],
          receipt: { outputs: [output("contribution_per_workflow", "6.25", MONEY, "high band")] },
        },
      ],
      thresholds: [
        {
          axis_key: "volume",
          dimension: "workflow_volume",
          failure: "margin_below_target",
          status: {
            crossed: {
              left_value: "50",
              left_failed: true,
              right_value: "200",
              right_failed: false,
            },
          },
        },
        {
          axis_key: "volume",
          dimension: "workflow_volume",
          failure: "review_capacity_exceeded",
          status: "non_monotonic",
        },
      ],
      termination: { cancelled: { evaluated_cells: 2, total_cells: 9 } },
      input_digest: "sha256:sens-in",
      output_digest: "sha256:sens-out",
    },
    completeness: "partial",
    refusals: [],
    citations: [
      {
        source_type: "spend_events",
        source_id: "spend:1",
        digest: "sha256:a",
        as_of: "2026-07-19T12:00:00Z",
      },
      {
        source_type: "value_ledger",
        source_id: "value:1",
        digest: null,
        as_of: "2026-07-05T12:00:00Z",
      },
    ],
    report_digest: "sha256:report",
  };
}

function proofFor(options) {
  return {
    method: "workflow_economics",
    assumptions: [],
    data_used: [],
    authoritative_calculation: analysis(options),
    narrative: {
      summary: "Deterministic workflow economics calculation completed.",
      numeric_authority: false,
    },
    recommendations: [],
    tasks_created: [],
    authority: { analytics_only: true, can_approve: false, can_dispatch: false },
  };
}

test(
  "browser proof: workflow economics report renders accessibly and gates comparison",
  {
    skip: !baseUrl || (!chromeExecutable && !chromeCdpUrl),
    timeout: 60_000,
  },
  async () => {
    const browser = chromeCdpUrl
      ? await chromium.connectOverCDP(chromeCdpUrl, { timeout: 10_000 })
      : await chromium.launch({
          headless: true,
          executablePath: chromeExecutable,
          timeout: 15_000,
        });
    const context = await browser.newContext({
      viewport: { width: 390, height: 900 },
      reducedMotion: "reduce",
    });
    const page = await context.newPage();
    const origin = new URL(baseUrl).origin;
    const externalRequests = [];
    const logs = [];
    const mutations = [];

    const json = (route, payload, status = 200) =>
      route.fulfill({
        status,
        contentType: "application/json",
        body: JSON.stringify(payload),
      });

    page.on("console", (message) => {
      if (["error", "warning"].includes(message.type()))
        logs.push(`${message.type()}: ${message.text()}`);
    });
    page.on("pageerror", (error) => logs.push(`pageerror: ${error.message}`));
    page.on("request", (request) => {
      const url = new URL(request.url());
      if (url.origin !== origin && url.protocol !== "data:") externalRequests.push(request.url());
    });

    await installBrowserCompanySession(page, baseUrl, companyId);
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
          companies: [
            {
              id: companyId,
              slug: "browser-proof",
              display_name: "Browser proof company",
              created_at: "2026-07-18T00:00:00Z",
            },
          ],
        });
      }
      if (pathname === `/api/company/companies/${companyId}/scenarios`) {
        return json(route, {
          scenarios: [
            {
              id: scenarioId,
              title: "Invoice intake economics",
              prompt: "What does invoice intake cost per workflow?",
              scenario_type: "decision",
              status: "ready",
              updated_at: CALCULATED_AT,
              latest_report: { summary: "Deterministic workflow economics calculation completed." },
            },
          ],
        });
      }
      if (pathname === `/api/company/companies/${companyId}/scenarios/${scenarioId}`) {
        return json(route, {
          reports: [
            {
              id: "report-current",
              summary: "current run",
              created_at: CALCULATED_AT,
              proof: proofFor({
                formulaVersion: "workflow-economics.formula.v1",
                totalCost: "600.00",
                snapshotDigest: `sha256:${"b".repeat(64)}`,
              }),
            },
            {
              id: "report-compatible",
              summary: "compatible earlier run",
              created_at: "2026-07-13T12:00:00Z",
              proof: proofFor({
                formulaVersion: "workflow-economics.formula.v1",
                totalCost: "550.00",
                snapshotDigest: `sha256:${"a".repeat(64)}`,
              }),
            },
            {
              id: "report-incompatible",
              summary: "older formula run",
              created_at: "2026-07-06T12:00:00Z",
              proof: proofFor({
                formulaVersion: "workflow-economics.formula.v0",
                totalCost: "500.00",
                snapshotDigest: `sha256:${"a".repeat(64)}`,
              }),
            },
          ],
        });
      }
      if (pathname === `/api/company/companies/${companyId}/projects`)
        return json(route, { projects: [] });
      if (pathname === `/api/company/companies/${companyId}/agents`)
        return json(route, { agents: [] });
      if (pathname === `/api/company/companies/${companyId}/tasks`)
        return json(route, { tasks: [] });
      if (pathname === `/api/company/companies/${companyId}/memory/artifacts`) {
        return json(route, { artifacts: [] });
      }
      return json(route, { error: `unexpected local proof request: ${method} ${pathname}` }, 404);
    });

    try {
      await page.goto(`${baseUrl.replace(/\/$/, "")}/workspace/scenarios`, {
        waitUntil: "domcontentloaded",
        timeout: 20_000,
      });

      // The economics section is exposed as a named region, not an anonymous div.
      const economics = page.getByRole("region", { name: "Workflow economics" });
      await economics.waitFor({ timeout: 20_000 });

      // Base economics values come from the receipt verbatim.
      await economics
        .getByRole("table", { name: /copied verbatim from the calculator receipt/ })
        .waitFor();
      await economics
        .getByRole("rowheader", { name: "Contribution per workflow" })
        .first()
        .waitFor();
      await economics.getByText("4.50 USD").first().waitFor();
      await economics.getByText("600.00 USD").first().waitFor();

      // An undefined output is explicitly unknown and draws no bar. Rendering it
      // as "0.00 USD" or an empty cell would be the failure this pins.
      await economics.getByText("Unknown (spend has not settled)").first().waitFor();
      await economics.getByText("no bar — the value is unknown").first().waitFor();

      // Break-even is its own table, not another cost line.
      await economics.getByRole("rowheader", { name: "Break-even volume" }).waitFor();

      // Partial evidence, assumptions, and the unknown input are all stated.
      await economics.getByText("This report is not a complete picture.").waitFor();
      await economics.getByText(/never coerced to zero/).waitFor();
      await economics.getByText(/Assumption-backed inputs/).waitFor();

      // Evidence states are distinguishable by their written labels.
      await economics.getByText("Observed", { exact: true }).first().waitFor();
      await economics.getByText("Estimated", { exact: true }).first().waitFor();
      await economics.getByText("Unknown", { exact: true }).first().waitFor();

      // Sensitivity bands, the cancelled-grid warning, and threshold verdicts.
      await economics.getByText("Cancelled before the grid completed").waitFor();
      await economics.getByText(/Evaluated 2 of 9 cells/).waitFor();
      await economics.getByText("discontinuous from the previous point on this axis").waitFor();
      await economics.getByRole("rowheader", { name: "Margin below target" }).waitFor();
      await economics.getByText(/Threshold crossed Between 50 \(fails\) and 200\./).waitFor();
      await economics.getByText("Non-monotonic — no single threshold").waitFor();

      // Freshness is anchored to the run's own calculation time.
      await economics.getByText(/Oldest cited source at calculation time: 15d/).waitFor();

      // ── Comparison is keyboard-operable and rule-gated ────────────────────
      const baseline = economics.getByLabel("Baseline run");
      await baseline.waitFor();
      await baseline.focus();
      assert.equal(
        await page.evaluate(() => document.activeElement?.tagName.toLowerCase()),
        "select",
        "the baseline control must be reachable and focusable by keyboard",
      );

      // An older formula version must refuse the comparison outright.
      await baseline.selectOption("report-incompatible");
      await economics.getByText("These runs cannot be compared.").waitFor();
      await economics.getByText(/Formula version:/).waitFor();
      assert.equal(
        await economics.getByRole("table", { name: /no delta is computed/ }).count(),
        0,
        "an incompatible pair must not render a comparison table",
      );

      // A compatible run compares, and the snapshot difference is disclosed.
      await baseline.selectOption("report-compatible");
      const comparison = economics.getByRole("table", { name: /no delta is computed/ });
      await comparison.waitFor();
      await comparison.getByText("Higher in the newer run").first().waitFor();
      await comparison.getByText("Unchanged").first().waitFor();
      await economics.getByText(/These runs differ in ways that affect the comparison\./).waitFor();
      await economics.getByText(/Evidence snapshot:/).waitFor();

      // Lineage drill-down opens from the keyboard and reveals the integrity
      // digests. Keyboard activation is asserted rather than a pointer click
      // because the disclosure must work without a mouse.
      const lineage = economics.locator("summary", { hasText: "Source lineage and integrity" });
      await lineage.focus();
      await page.keyboard.press("Enter");
      await economics.getByText("sha256:report").first().waitFor();
      await economics.getByText("no digest recorded").first().waitFor();

      // Every table is captioned and row-anchored for screen readers.
      const tableAudit = await economics.evaluate((node) => {
        const tables = [...node.querySelectorAll("table")];
        return {
          tables: tables.length,
          captioned: tables.filter((table) => !!table.querySelector("caption")).length,
          rowAnchored: tables.filter((table) => !!table.querySelector('tbody th[scope="row"]'))
            .length,
          columnHeaders: tables.filter((table) => !!table.querySelector('thead th[scope="col"]'))
            .length,
        };
      });
      assert.ok(tableAudit.tables >= 5, `expected >= 5 tables, saw ${tableAudit.tables}`);
      assert.equal(tableAudit.captioned, tableAudit.tables, "every table needs a caption");
      assert.equal(tableAudit.rowAnchored, tableAudit.tables, "every table needs row headers");
      assert.equal(tableAudit.columnHeaders, tableAudit.tables, "every table needs column headers");

      // Read-only surface, quiet hydration, and no mobile overflow.
      assert.deepEqual(mutations, []);
      assert.deepEqual(externalRequests, []);
      assert.deepEqual(logs, []);
      assert.equal(
        await page.evaluate(
          () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
        ),
        0,
        "the mobile economics surface must not overflow horizontally",
      );

      // Optional visual capture for review; assertions above are the contract.
      if (process.env.HSM_ECONOMICS_SCREENSHOT) {
        await page.setViewportSize({ width: 1280, height: 1400 });
        await economics.scrollIntoViewIfNeeded();
        await page.screenshot({ path: process.env.HSM_ECONOMICS_SCREENSHOT, fullPage: true });
      }
    } finally {
      await context.close();
      await browser.close();
    }
  },
);
