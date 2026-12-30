import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";
import { installWorkspaceSession } from "./workspace-session-fixture.mjs";

const baseUrl = process.env.HSM_CONSOLE_URL;
const chromeExecutable = process.env.HSM_CHROME_EXECUTABLE;
const chromeCdpUrl = process.env.HSM_CHROME_CDP_URL;
const requireFromConsole = createRequire(new URL("../package.json", import.meta.url));
const { chromium } = requireFromConsole("playwright");

const companyId = "11111111-1111-4111-8111-111111111111";
const channelId = "22222222-2222-4222-8222-222222222222";
const messageId = "33333333-3333-4333-8333-333333333333";

/**
 * This is presentation/request-shape proof only. Authentication and durable
 * receipt authority are covered by the owner-cookie + live-PostgreSQL E2E;
 * the browser receives a controlled local Company API so its controls can be
 * exercised without an ambient principal token or a provider/model runtime.
 */
test(
  "browser smoke: durable coordination uses keyboard-native bounded receipt controls",
  {
    skip: !baseUrl || (!chromeExecutable && !chromeCdpUrl),
    timeout: 30_000,
  },
  async () => {
    const browser = chromeCdpUrl
      ? await chromium.connectOverCDP(chromeCdpUrl, { timeout: 10_000 })
      : await chromium.launch({
          headless: true,
          executablePath: chromeExecutable,
          timeout: 10_000,
        });
    const context = await browser.newContext({
      viewport: { width: 390, height: 900 },
      reducedMotion: "reduce",
    });
    const page = await context.newPage();
    const origin = new URL(baseUrl).origin;
    const externalRequests = [];
    const logs = [];
    const failedResponses = [];
    const calls = [];
    let visible = true;
    let presence = false;
    let sent = false;
    let ledger = [];

    const json = (route, payload, status = 200) =>
      route.fulfill({
        status,
        contentType: "application/json",
        body: JSON.stringify(payload),
      });
    const base = `/api/company/companies/${companyId}/agent-channels`;
    const activateWithKeyboard = async (control) => {
      await control.focus();
      await page.keyboard.press("Enter");
    };

    page.on("console", (message) => {
      if (["error", "warning"].includes(message.type()))
        logs.push(`${message.type()}: ${message.text()}`);
    });
    page.on("pageerror", (error) => logs.push(`pageerror: ${error.message}`));
    page.on("response", (response) => {
      if (response.status() >= 400) failedResponses.push(`${response.status()} ${response.url()}`);
    });
    page.on("request", (request) => {
      const url = new URL(request.url());
      if (url.origin !== origin && url.protocol !== "data:") externalRequests.push(request.url());
    });

    await page.route("**/api/company/**", async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const { pathname } = url;
      const method = request.method();
      const body = request.postDataJSON?.() ?? null;
      const record = { method, pathname, body };
      calls.push(record);

      if (method === "GET" && pathname === "/api/company/health") {
        return json(route, { postgres_configured: true, postgres_ok: true });
      }
      if (method === "GET" && pathname === "/api/company/companies") {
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
      // Workspace chrome loads these independent summaries around every
      // workspace page. Return their real empty response shapes so this focused
      // coordination test does not manufacture unrelated console errors.
      if (method === "GET" && pathname === `/api/company/companies/${companyId}/projects`)
        return json(route, { projects: [] });
      if (method === "GET" && pathname === `/api/company/companies/${companyId}/agents`)
        return json(route, { agents: [] });
      if (method === "GET" && pathname === `/api/company/companies/${companyId}/tasks`)
        return json(route, { tasks: [] });
      if (method === "GET" && pathname === `/api/company/companies/${companyId}/memory/artifacts`)
        return json(route, { artifacts: [] });
      if (method === "GET" && pathname === base) {
        return json(route, { channels: [{ id: channelId, kind: "named", name: "browser-proof" }] });
      }
      if (method === "GET" && pathname === `${base}/${channelId}/messages`) {
        const messages = visible
          ? [
              {
                id: messageId,
                sequence: 7,
                sender: "operator",
                body: sent ? "browser durable handoff" : "initial durable handoff",
                created_at: "2026-07-18T00:00:00Z",
              },
            ]
          : [];
        return json(route, { messages });
      }
      if (method === "POST" && pathname === `${base}/${channelId}/cursor`) {
        assert.deepEqual(body, { through_seq: 7 });
        return json(route, { advanced: true });
      }
      if (method === "GET" && pathname === `${base}/${channelId}/presence`) {
        const observedAt = new Date();
        const heartbeatAt = new Date(observedAt.getTime() - 5_000);
        const expiresAt = new Date(observedAt.getTime() + 55_000);
        return json(route, {
          present: presence ? ["operator"] : [],
          presence: presence
            ? [
                {
                  principal: "operator",
                  last_heartbeat: heartbeatAt.toISOString(),
                  expires_at: expiresAt.toISOString(),
                },
              ]
            : [],
          observed_at: observedAt.toISOString(),
        });
      }
      if (method === "POST" && pathname === `${base}/${channelId}/presence`) {
        assert.deepEqual(body, { ttl_secs: 60 });
        presence = true;
        return json(route, { refreshed: true });
      }
      if (method === "GET" && pathname === `${base}/${channelId}/moderation`)
        return json(route, { entries: ledger });
      if (method === "POST" && pathname === `${base}/${channelId}/messages`) {
        assert.ok(body?.idempotency_key && body.idempotency_key.length > 0);
        assert.match(body.idempotency_key, /^[0-9a-f-]{36}$/i);
        assert.equal(body?.body, "browser durable handoff");
        assert.deepEqual(body?.attachment_refs, []);
        sent = true;
        return json(route, { id: "44444444-4444-4444-8444-444444444444" });
      }
      if (
        method === "POST" &&
        pathname === `/api/company/companies/${companyId}/agent-channel-messages/${messageId}/ack`
      ) {
        assert.deepEqual(body, {});
        return json(route, { acknowledged: true });
      }
      if (
        method === "POST" &&
        pathname ===
          `/api/company/companies/${companyId}/agent-channel-messages/${messageId}/moderation`
      ) {
        assert.equal(body?.action, "hide");
        assert.equal(body?.reason, "browser visibility proof");
        visible = false;
        ledger = [
          {
            message_id: messageId,
            message_sequence: 7,
            sender: "operator",
            message_created_at: "2026-07-18T00:00:00Z",
            action: "hide",
            reason: body.reason,
            actor: "operator",
            event_sequence: 1,
            event_created_at: "2026-07-18T00:00:01Z",
          },
        ];
        return json(route, { recorded: true });
      }
      return json(route, { error: `unexpected local proof request: ${method} ${pathname}` }, 404);
    });

    try {
      await installWorkspaceSession(page, companyId);
      await page.goto(`${baseUrl.replace(/\/$/, "")}/workspace/coordination`, {
        waitUntil: "domcontentloaded",
        timeout: 15_000,
      });
      const surface = page.getByTestId("coordination-surface");
      await surface.waitFor();
      const channel = surface.getByRole("button", { name: /browser-proof.*named/i });
      await channel.waitFor();

      await channel.focus();
      assert.equal(
        await page.evaluate(() => document.activeElement?.textContent?.includes("browser-proof")),
        true,
      );
      await page.keyboard.press("Enter");
      await page.getByText("initial durable handoff").waitFor();
      assert.equal(await channel.getAttribute("aria-pressed"), "true");

      await activateWithKeyboard(page.getByRole("button", { name: "I am present" }));
      await page.getByText("Presence refreshed for 60 seconds").waitFor();
      assert.ok(await page.getByText("operator", { exact: true }).count());
      await page.getByText(/since heartbeat · expires in/).waitFor();

      await activateWithKeyboard(page.getByRole("button", { name: "Acknowledge" }));
      await page.getByText("Acknowledgement recorded for sequence 7.").waitFor();

      await page.getByLabel("New durable message").fill("browser durable handoff");
      await activateWithKeyboard(page.getByRole("button", { name: "Send durable message" }));
      await page.getByText("Durable message recorded with its governance receipt.").waitFor();
      await surface.getByText("browser durable handoff", { exact: true }).waitFor();

      await activateWithKeyboard(page.getByRole("button", { name: "Moderate visibility" }));
      await page.getByLabel(/Visibility fact/).fill("browser visibility proof");
      await activateWithKeyboard(page.getByRole("button", { name: "Hide from ordinary delivery" }));
      await page.getByText("hide fact recorded. The original message was not modified.").waitFor();
      await page.getByText("No visible messages after this cursor.").waitFor();
      assert.ok(await page.getByText("browser visibility proof").count());

      assert.ok(
        calls.some((call) => call.method === "POST" && call.pathname.endsWith("/presence")),
      );
      assert.ok(calls.some((call) => call.method === "POST" && call.pathname.endsWith("/ack")));
      assert.ok(
        calls.some((call) => call.method === "POST" && call.pathname.endsWith("/moderation")),
      );
      assert.deepEqual(externalRequests, []);
      assert.deepEqual(logs, [], `browser console errors: ${failedResponses.join(", ")}`);
      assert.equal(
        await page.evaluate(
          () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
        ),
        0,
        "the mobile coordination surface must not overflow horizontally",
      );
    } finally {
      await context.close();
      await browser.close();
    }
  },
);
