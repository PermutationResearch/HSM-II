import assert from "node:assert/strict";
import { createRequire } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";

const requireFromOpenUi = createRequire(
  new URL("../../../integrations/company-os-openui/package.json", import.meta.url),
);
const executablePath = process.env.HSM_CHROME_EXECUTABLE;
const origin = "http://localhost:46297";
const runs = "/api/company/companies/company-1/agent-runs";
const run = {
  id: "run-1",
  company_id: "company-1",
  status: "success",
  task_id: "source",
  meta: {},
  summary: "Completed maintenance",
  external_system: "local",
};
const correction = {
  id: "fix",
  kind: "correction",
  body: "Check the work order first",
  actor: "operator",
  run_id: run.id,
};

async function panel(t, projectId, feedback) {
  const { build } = requireFromOpenUi("esbuild");
  const { outputFiles } = await build({
    stdin: {
      loader: "jsx",
      resolveDir: fileURLToPath(new URL("..", import.meta.url)),
      contents: `
        import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
        import { createRoot } from "react-dom/client";
        import { AgentRunsPanel } from "./app/components/console/AgentRunsPanel";
        createRoot(document.getElementById("root")).render(
          <QueryClientProvider client={new QueryClient()}>
            <AgentRunsPanel apiBase="" companyId="company-1" agentId="agent-1" />
          </QueryClientProvider>
        );`,
    },
    bundle: true,
    write: false,
    jsx: "automatic",
    define: { "process.env.NODE_ENV": '"production"' },
  });
  const browser = await chromium.launch({ executablePath });
  t.after(() => browser.close());
  const page = await browser.newPage();
  page.setDefaultTimeout(3500);
  const posts = [];
  await page.route("**/*", async (route) => {
    const request = route.request();
    const { pathname } = new URL(request.url());
    if (pathname === "/")
      return route.fulfill({ contentType: "text/html", body: '<div id="root"></div>' });
    if (pathname === runs) return route.fulfill({ json: { runs: [run] } });
    if (pathname === runs + "/run-1")
      return route.fulfill({ json: { run, project_id: projectId, feedback } });
    if (pathname.endsWith("/self-improvement/summary")) return route.fulfill({ json: {} });
    if (pathname === runs + "/run-1/feedback/fix/promote-task" && request.method() === "POST") {
      const body = request.postDataJSON();
      posts.push(body);
      if (body.coach_project && posts.length === 1) {
        return route.fulfill({ status: 403, json: { error: "Human approval required" } });
      }
      return route.fulfill({
        status: 201,
        json: { task: { id: "task-1" }, coach_project: body.coach_project === true },
      });
    }
    return route.abort();
  });
  await page.goto(origin);
  await page.addScriptTag({ content: "window.process={env:{}};" + outputFiles[0].text });
  await page.getByRole("button", { name: /Completed maintenance/ }).click();
  const promote = page.getByRole("button", { name: "Promote to task" });
  await promote.first().click();
  return {
    page,
    posts,
    promote,
    coach: page.getByRole("checkbox", { name: /coach/i }),
    create: page.getByRole("button", { name: "Create task" }),
  };
}

const browserOnly = { skip: !executablePath && "set HSM_CHROME_EXECUTABLE to run" };

test(
  "project coaching requires a named persona, explicit consent and a successful promotion",
  browserOnly,
  async (t) => {
    const { page, posts, promote, coach, create } = await panel(t, "project-1", [
      correction,
      { ...correction, id: "oversized", body: "é".repeat(2049) },
      { ...correction, id: "comment", kind: "comment" },
    ]);
    assert.equal(await coach.isChecked(), false);
    await coach.check();
    assert.equal(await create.isDisabled(), true);
    await promote.last().click();
    assert.equal(await coach.count(), 0, "comments are ineligible");
    await promote.nth(1).click();
    assert.equal(await coach.isDisabled(), true, "the coaching limit counts bytes");
    assert.equal(await create.isEnabled(), true, "one-off promotion is still available");
    await promote.first().click();
    assert.equal(await coach.isChecked(), false, "switching feedback clears consent");
    await coach.check();
    const owner = page.getByRole("textbox", { name: /owner persona/i });
    await owner.fill("   ");
    assert.equal(await create.isDisabled(), true);
    await owner.fill(" ops ");
    await create.click();
    await page.getByRole("alert").filter({ hasText: "Human approval required" }).waitFor();
    assert.equal(await coach.isChecked(), true);
    assert.deepEqual(posts, [
      { title: correction.body, owner_persona: "ops", coach_project: true },
    ]);
    await create.click();
    await page
      .getByRole("status")
      .filter({ hasText: /coaching.*ops/i })
      .waitFor();
  },
);

test("a correction outside a project still creates a one-off task", browserOnly, async (t) => {
  const { page, posts, coach, create } = await panel(t, null, [correction]);
  assert.equal(await coach.isDisabled(), true);
  await page.getByText(/requires a project/i).waitFor();
  await create.click();
  await create.waitFor({ state: "detached" });
  assert.deepEqual(posts, [{ title: correction.body }]);
});
