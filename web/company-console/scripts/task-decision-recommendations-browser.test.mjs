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
const taskId = "22222222-2222-4222-8222-222222222222";
const episodeId = "33333333-3333-4333-8333-333333333333";
const receiptId = "44444444-4444-4444-8444-444444444444";
const origin = "http://localhost:46297";
const episodesPath = `/api/company/companies/${companyId}/decision-episodes`;

test(
  "task detail requests a Codex recommendation and reloads its checkpoint evidence",
  { skip },
  async (t) => {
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
        import { TaskDecisionRecommendations } from "./app/components/console/TaskDecisionRecommendations";

        createRoot(document.getElementById("root")).render(
          <QueryClientProvider client={new QueryClient()}>
            <TaskDecisionRecommendations taskId="${taskId}" />
          </QueryClientProvider>,
        );
      `,
      },
      plugins: [
        {
          name: "workspace-owner-session",
          setup(builder) {
            builder.onResolve({ filter: /\/WorkspaceContext$/ }, () => ({
              path: "owner",
              namespace: "session",
            }));
            builder.onLoad({ filter: /.*/, namespace: "session" }, () => ({
              contents: `export function useWorkspace() {
            return { apiBase: "", companyId: "${companyId}", companySelectionPending: false,
              companySession: { companyId: "${companyId}", role: "owner" } };
          }`,
            }));
          },
        },
      ],
      bundle: true,
      write: false,
      format: "iife",
      jsx: "automatic",
      define: { "process.env.NODE_ENV": '"production"' },
    });
    const browser = await chromium.launch({ executablePath: chromeExecutable });
    t.after(() => browser.close());
    const page = await browser.newPage();
    const requests = [];
    let recommendationRequested = false;
    await page.route(`${origin}/**`, async (route) => {
      const request = route.request();
      const { pathname, search } = new URL(request.url());
      if (pathname === "/fixture") {
        return route.fulfill({
          contentType: "text/html",
          body: '<div id="root"></div><script src="/fixture.js"></script>',
        });
      }
      if (pathname === "/fixture.js") {
        return route.fulfill({ contentType: "text/javascript", body: bundle.text });
      }
      if (pathname === `${episodesPath}/${episodeId}/recommend-with-codex`) {
        requests.push({
          method: request.method(),
          key: await request.headerValue("idempotency-key"),
          data: request.postData(),
        });
        recommendationRequested = true;
        return route.fulfill({ json: {} });
      }
      if (pathname === episodesPath && search === `?task_id=${taskId}`) {
        return route.fulfill({
          json: {
            episodes: [
              {
                episode_id: episodeId,
                decision_key: "fixture",
                dri_ref: "owner",
                opened_at: "now",
                outcome_horizon_at: "later",
              },
            ],
          },
        });
      }
      if (pathname === `${episodesPath}/${episodeId}/story`) {
        return route.fulfill({
          json: {
            story: {
              schema: "company_os.decision_story.v1",
              decision_key: "fixture",
              open: {
                episode_id: episodeId,
                task_id: taskId,
                question: "Choose the next action",
                opened_at: "now",
                alternatives: [{ key: "a", label: "Action A" }],
              },
              recommendations: recommendationRequested
                ? [
                    {
                      option_key: "a",
                      rationale: "Works with the available evidence.",
                      model_provenance: {
                        provider: "codex",
                        requested_model: "requested-model",
                        reported_model: null,
                        checkpoint: null,
                        provider_thread_id: "thread-id",
                        inference_receipt_id: receiptId,
                        input_digest: "in",
                        output_digest: "out",
                      },
                    },
                  ]
                : [],
              interventions: [],
              resolution: null,
              outcomes: [],
            },
          },
        });
      }
      return route.fulfill({
        status: 404,
        json: { error: `Unexpected request ${pathname}${search}` },
      });
    });

    await page.goto(`${origin}/fixture`);
    await page.getByRole("button", { name: "Get Codex recommendation" }).click({ timeout: 5000 });
    await page.getByText("Recommended Action A", { exact: true }).waitFor({ timeout: 5000 });
    assert.equal(requests.length, 1);
    assert.equal(requests[0].method, "POST");
    assert.match(requests[0].key, /^[0-9a-f-]{36}$/);
    assert.equal(requests[0].data, null);
    assert.equal(await page.getByText("requested-model", { exact: true }).count(), 1);
    assert.equal(await page.getByText("Reported model", { exact: true }).count(), 0);
    assert.equal(await page.getByText("Unavailable from provider", { exact: true }).count(), 1);
    assert.equal(await page.getByText(receiptId, { exact: true }).count(), 1);
  },
);
