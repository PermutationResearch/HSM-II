import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";

const chromeExecutable = process.env.HSM_CHROME_EXECUTABLE;
const skip = !chromeExecutable && "set HSM_CHROME_EXECUTABLE to run";
const requireFromOpenUi = createRequire(
  new URL("../../../integrations/company-os-openui/package.json", import.meta.url),
);

const companyId = "11111111-1111-4111-8111-111111111111";
const originalTask = "22222222-2222-4222-8222-222222222222";
const alternativeTask = "33333333-3333-4333-8333-333333333333";
const decisionId = "44444444-4444-4444-8444-444444444444";
const schema = "company_os.control.v2";
const origin = "http://localhost:46297";

async function handoff(t, selectedTask) {
  const { build } = requireFromOpenUi("esbuild");
  const {
    outputFiles: [bundle],
  } = await build({
    stdin: {
      loader: "jsx",
      resolveDir: fileURLToPath(new URL("..", import.meta.url)),
      contents: `
        import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
        import { createRoot } from "react-dom/client";
        import { AppRouterContext } from "next/dist/shared/lib/app-router-context.shared-runtime.js";
        import { FlywheelClaimHandoff } from "./app/components/workspace/FlywheelClaimHandoff";

        createRoot(document.getElementById("root")).render(
          <AppRouterContext.Provider value={{ replace() {} }}>
            <QueryClientProvider client={new QueryClient()}>
              <FlywheelClaimHandoff apiBase="" companyId="${companyId}"
                requestedCompanyId="${companyId}" taskId="${originalTask}"
                beadId="hsm-original" handoffId="fixture" />
            </QueryClientProvider>
          </AppRouterContext.Provider>,
        );
      `,
    },
    bundle: true,
    write: false,
    format: "iife",
    jsx: "automatic",
    define: { "process.env": "{}", "process.env.NODE_ENV": '"production"' },
  });
  const browser = await chromium.launch({ executablePath: chromeExecutable });
  t.after(() => browser.close());
  const page = await browser.newPage();
  const requests = [];
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.stack ?? error.message));
  await page.route(`${origin}/**`, async (route) => {
    const request = route.request();
    const { pathname } = new URL(request.url());
    if (pathname === "/fixture") {
      return route.fulfill({
        contentType: "text/html",
        body: '<div id="root"></div><script src="/fixture.js"></script>',
      });
    }
    if (pathname === "/fixture.js") {
      return route.fulfill({ contentType: "text/javascript", body: bundle.text });
    }
    if (pathname === "/api/governance-session") {
      return route.fulfill({ json: { active: true } });
    }
    const input = request.postDataJSON();
    requests.push({ pathname, input });
    if (pathname.endsWith("/selection-decisions")) {
      return route.fulfill({
        json: {
          decision_id: decisionId,
          recommendation: {
            task_id: selectedTask,
            title: "Selected task title",
            bead_evidence: {
              bead_id: selectedTask === originalTask ? "hsm-original" : "hsm-alternative",
            },
          },
        },
      });
    }
    if (pathname === "/api/company/control/v2/query") {
      const workId = input.query.work_id;
      return route.fulfill({
        json: {
          schema,
          company_id: companyId,
          allowed_action_offers: [
            {
              offer_token: `offer-for-${workId}`,
              expires_at: new Date(Date.now() + 60_000).toISOString(),
              binding: { company_id: companyId, work_id: workId, operation: "claim_work" },
            },
          ],
          result: { result_type: "operating_context", data: { work_id: workId } },
        },
      });
    }
    if (pathname === "/api/company/control/v2/command") {
      return route.fulfill({
        json: {
          schema,
          company_id: companyId,
          work_id: input.work_id,
          status: "pending",
          receipt_id: "claim-receipt",
        },
      });
    }
    return route.fulfill({ status: 404, json: { error: "Unexpected fixture route" } });
  });
  await page.goto(`${origin}/fixture`);
  try {
    await page.getByRole("button", { name: "Prepare governed claim" }).click({ timeout: 5_000 });
  } catch (cause) {
    throw new Error(`Could not start the claim handoff. Browser errors: ${errors.join(", ")}`, {
      cause,
    });
  }
  return { page, requests };
}

test(
  "guided claim sends the recorded selection and the scoped offer on the first click",
  { skip },
  async (t) => {
    const { page, requests } = await handoff(t, originalTask);
    await page.getByText("claim-receipt", { exact: true }).waitFor();
    assert.equal(requests.length, 3);
    assert.equal(requests[0].input.task_id, originalTask);
    assert.equal(requests[1].input.query.work_id, originalTask);
    assert.equal(requests[2].input.offer_token, `offer-for-${originalTask}`);
    assert.deepEqual(requests[2].input.command, {
      operation: "claim_work",
      selection_decision_id: decisionId,
    });
  },
);

test(
  "an alternate Flywheel selection requires confirmation before it requests a claim offer",
  { skip },
  async (t) => {
    const { page, requests } = await handoff(t, alternativeTask);
    await page
      .getByText(/Selected task title.*hsm-alternative|hsm-alternative.*Selected task title/)
      .waitFor({ timeout: 5_000 });
    assert.deepEqual(
      requests.map(({ pathname }) => pathname),
      [`/api/company/companies/${companyId}/flywheel/selection-decisions`],
    );

    await page.getByRole("button", { name: "Prepare claim for hsm-alternative" }).click();
    await page.getByText("claim-receipt", { exact: true }).waitFor();
    assert.equal(requests[1].input.query.work_id, alternativeTask);
    assert.equal(requests[2].input.work_id, alternativeTask);
    assert.equal(requests[2].input.offer_token, `offer-for-${alternativeTask}`);
    assert.equal(requests[2].input.command.selection_decision_id, decisionId);
  },
);
