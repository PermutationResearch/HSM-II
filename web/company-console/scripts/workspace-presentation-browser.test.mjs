import assert from "node:assert/strict";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { chromium } from "playwright";

const baseUrl = process.env.HSM_CONSOLE_URL;
const executablePath = process.env.HSM_CHROME_EXECUTABLE;
const companyId = "11111111-1111-4111-8111-111111111111";
const taskId = "22222222-2222-4222-8222-222222222222";

test(
  "task workspace parks and restores through reload with unchanged execution and current ledger views",
  {
    skip: !baseUrl || !executablePath,
    timeout: 60_000,
  },
  async () => {
    const browser = await chromium.launch({ headless: true, executablePath });
    const context = await browser.newContext({ viewport: { width: 390, height: 900 } });
    await context.addInitScript(() => window.localStorage.setItem("pc-ws-sidebar-open", "0"));
    const page = await context.newPage();
    let session = null;
    const mutations = [];
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    const task = {
      id: taskId,
      company_id: companyId,
      title: "Ship proof",
      state: "working",
      specification: "A useful brief",
      run: { run_id: "run-proof", status: "running", tool_calls: 2, log_tail: "working" },
      workspace_attachment_paths: ["proof.md"],
    };
    const json = (route, payload, status = 200) =>
      route.fulfill({ status, contentType: "application/json", body: JSON.stringify(payload) });
    await page.route("**/api/**", async (route) => {
      const request = route.request();
      const path = new URL(request.url()).pathname;
      const method = request.method();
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
      if (method !== "GET") {
        mutations.push({ path, method });
        if (path !== `/api/company/companies/${companyId}/thread-sessions` || method !== "PUT")
          return json(route, { error: "unexpected mutation" }, 405);
        const payload = request.postDataJSON();
        if (payload.expected_state_revision !== (session?.state.revision ?? 0))
          return json(route, { error: "stale revision" }, 409);
        session = {
          company_id: companyId,
          session_key: payload.session_key,
          state: payload.state,
          is_active: payload.is_active,
        };
        return json(route, { session });
      }
      if (path.endsWith("/thread-sessions"))
        return json(route, { sessions: session ? [session] : [] });
      if (path.endsWith("/tasks")) return json(route, { tasks: [task] });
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
      return json(route, {
        agents: [],
        projects: [],
        artifacts: [],
        events: [],
        items: [],
        policies: [],
        tools: [],
        sessions: [],
      });
    });
    try {
      await page.goto(`${baseUrl}/workspace/task-workspaces?task=${taskId}`);
      await page.getByRole("button", { name: "Show workspace navigation", exact: true }).waitFor();
      const surface = page.getByRole("region", { name: "Resumable task workspace" });
      await surface.getByText("Run: running", { exact: true }).waitFor();
      await surface.getByRole("button", { name: "Task notebook", exact: true }).click();
      await surface.getByText("A useful brief", { exact: true }).waitFor();
      await surface.getByRole("button", { name: "Park view", exact: true }).click();
      await surface.getByRole("status").filter({ hasText: "Parked · saved revision 1" }).waitFor();
      await page.reload();
      await page.getByRole("button", { name: "Show workspace navigation", exact: true }).waitFor();
      await surface.getByText("A useful brief", { exact: true }).waitFor();
      await surface.getByRole("button", { name: "Restore view", exact: true }).click();
      await surface.getByRole("status").filter({ hasText: "Open · saved revision 2" }).waitFor();
      assert.equal(session.state.parked, false);
      assert.equal(session.is_active, true);
      assert.equal(task.state, "working");
      assert.equal(task.run.status, "running");
      assert.deepEqual(mutations, [
        { path: `/api/company/companies/${companyId}/thread-sessions`, method: "PUT" },
        { path: `/api/company/companies/${companyId}/thread-sessions`, method: "PUT" },
      ]);
      assert.deepEqual(errors, []);
      if (process.env.HSM_SCREENSHOT_PATH)
        await page.screenshot({ path: process.env.HSM_SCREENSHOT_PATH, fullPage: true });
      assert.equal(
        await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth),
        false,
        "mobile surface must not overflow",
      );
    } catch (error) {
      console.error("Workspace browser URL", page.url());
      console.error("Workspace browser errors", errors);
      console.error((await page.locator("body").innerText()).slice(-5000));
      await page.screenshot({
        path: join(tmpdir(), "workspace-presentation-browser.png"),
        fullPage: true,
      });
      throw error;
    } finally {
      await context.close();
      await browser.close();
    }
  },
);
